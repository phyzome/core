//! Single-impact drums. A small bank of pitched modes and a separately
//! gated, filtered noise component; no delayed copies of the excitation.
use super::{DT, Layer, Noise, Note, Phase, RATE, Stereo, bandwidth, decay, smooth};
use crate::control::{Cursor, Param};
use crate::model::{Drum, Resonator};
use std::f32::consts::TAU;

// frequency ratio, level, decay rate in units of the patch length
type Mode = (f32, f32, f32);
const SKIN: [Mode; 5] = [
    (1., 0.99, 3.2),
    (2., 0.14, 8.),
    (3.06, 0.09, 11.),
    (5.2, 0.26, 23.),
    (14.8, 0.23, 43.),
];
const WOOD: [Mode; 5] = [
    (1., 0.72, 4.9),
    (1.68, 0.43, 6.8),
    (3.87, 0.27, 9.),
    (7.27, 0.47, 14.),
    (13.1, 0.38, 23.),
];
const METAL: [Mode; 5] = [
    (1.92, 0.34, 5.1),
    (2.75, 0.42, 4.),
    (4.39, 0.31, 5.9),
    (5.83, 0.37, 9.),
    (8.31, 0.24, 14.),
];

pub(super) fn patch(layer: &Layer) -> Drum {
    layer
        .drum
        .or_else(|| Drum::for_voice(&layer.voice))
        .unwrap()
}

/// One strike's pitch sweep: what is left of it, and its fall per sample.
#[derive(Clone)]
struct Sweep {
    octaves: f64,
    fall: f64,
}

impl Sweep {
    fn new(drum: &Drum) -> Option<Self> {
        (drum.sweep_semitones != 0.).then(|| Self {
            octaves: drum.sweep_semitones / 12.,
            fall: (-1000. / (drum.sweep_ms * RATE as f64)).exp(),
        })
    }

    /// The ratio to the written pitch at the next sample, from the strike on.
    fn step(&mut self) -> f64 {
        // Settled: stop before the rest decays into slow subnormal numbers.
        if self.octaves.abs() < 1e-12 {
            return 1.;
        }
        let ratio = self.octaves.exp2();
        self.octaves *= self.fall;
        ratio
    }
}

/// The level of a custom mode moved to `hz`: full to 18 kHz, where a written
/// bank ends, and gone by 19.5, before it can alias.
fn headroom(hz: f64) -> f64 {
    f64::from(smooth(((19_500. - hz) / 1_500.) as f32))
}

/// Whether a lane or gesture moves the patch, which each strike then takes as
/// it stands at its onset.
pub(super) fn moved(cursor: &Cursor) -> bool {
    [
        Param::Strike,
        Param::Damping,
        Param::Noise,
        Param::Body,
        Param::DecayMs,
        Param::TuneSemitones,
    ]
    .iter()
    .any(|&k| cursor.active(k))
}

pub(super) fn struck(base: Drum, cursor: &Cursor) -> Drum {
    let get = |key, fallback| cursor.get(key).map_or(fallback, f64::from);
    Drum {
        strike: get(Param::Strike, base.strike),
        damping: get(Param::Damping, base.damping),
        noise: get(Param::Noise, base.noise),
        body: get(Param::Body, base.body),
        decay_ms: get(Param::DecayMs, base.decay_ms),
        tune_semitones: get(Param::TuneSemitones, base.tune_semitones),
        ..base
    }
}

/// A custom bank, ringing from one strike.
#[derive(Clone)]
struct Ring {
    // Frequency, phase per frame, amplitude and its fall per frame.
    modes: [(f64, f64, f64, f64); crate::model::MAX_RESONATORS],
    len: usize,
    sweep: Option<Sweep>,
    // Sample time, run fast or slow by the sweep. All modes sweep alike, so
    // one clock gives every phase; without a sweep it counts whole samples.
    time: f64,
    release: usize,
    stop: usize,
    rise: f32,
    gain: f32,
    vel: f32,
}

impl Ring {
    fn new(
        bank: &[Resonator],
        // The bank's transposition, if it follows the note.
        shift: Option<f64>,
        sweep: Option<Sweep>,
        gate: usize,
        (rise, gain): (f32, f32),
        vel: f32,
    ) -> Self {
        let release = RATE / 25;
        // Absolute phase from sample time; the amplitude falls to 0.001 at T60.
        let mut modes = [(0., 0., 0., 0.); crate::model::MAX_RESONATORS];
        for (mode, spec) in modes.iter_mut().zip(bank) {
            let (mut hz, mut amplitude) = (spec.frequency_hz, spec.amplitude);
            if let Some(shift) = shift {
                hz *= shift;
                // A swept mode keeps moving: its level is taken at every sample.
                if sweep.is_none() {
                    amplitude *= headroom(hz);
                }
            }
            *mode = (
                hz,
                std::f64::consts::TAU * hz / RATE as f64,
                amplitude,
                (-3. * std::f64::consts::LN_10 * 1000. / (spec.decay_ms * RATE as f64)).exp(),
            );
        }
        Self {
            modes,
            len: bank.len(),
            sweep,
            time: 0.,
            release,
            stop: gate + release,
            rise,
            gain,
            vel,
        }
    }

    #[inline(always)]
    fn tick(&mut self, frame: &mut Stereo, i: usize) {
        let ratio = self.sweep.as_mut().map(Sweep::step);
        let mut hit = 0.;
        for (hz, step, amplitude, fall) in &mut self.modes[..self.len] {
            if *amplitude >= f32::MIN_POSITIVE as f64 {
                let mut wave = (*step * self.time).sin() * *amplitude;
                if let Some(ratio) = ratio {
                    wave *= headroom(*hz * ratio);
                }
                hit += wave;
                *amplitude *= *fall;
            }
        }
        self.time += ratio.unwrap_or(1.);
        let envelope = smooth(i as f32 * DT / self.rise)
            * smooth((self.stop - i) as f32 / self.release as f32);
        let y = hit as f32 * envelope * self.gain * self.vel * (0.78 + 0.22 * self.vel);
        frame[0] += y;
        frame[1] += y;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Thump,
    Rim,
    Tick,
}

/// The voice's own modes and its noise, from one strike.
#[derive(Clone)]
struct Skin {
    kind: Kind,
    drum: Drum,
    modes: &'static [Mode],
    pitch: f32,
    length: usize,
    release: usize,
    stop: usize,
    hp: f32,
    phases: [Phase; 5],
    noise: Noise,
    low: f32,
    wire: f32,
    soft: f32,
    sweep: Option<Sweep>,
    rise: f32,
    gain: f32,
    vel: f32,
}

impl Skin {
    #[inline(always)]
    fn tick(&mut self, frame: &mut Stereo, i: usize, cc: f32, tone: f32) {
        let vel = self.vel;
        let damp = self.drum.damping as f32;
        let strike = self.drum.strike as f32;
        let body = self.drum.body as f32;
        let t = i as f32 * DT;
        let age = i as f32 / self.length as f32;
        let color = 0.51 * tone + 0.36 * cc + 0.13 * vel;
        let envelope = smooth(t / self.rise) * smooth((self.stop - i) as f32 / self.release as f32);
        let mut pitch = self.pitch;
        let mut bend = match self.kind {
            Kind::Thump => {
                pitch * (1. + 1.45 * decay(t, 52.))
                    + strike * (350. + 750. * color) * decay(t, 480.)
            }
            Kind::Rim => pitch * (1. + 0.13 * strike * decay(t, 115.)),
            Kind::Tick => pitch,
        };
        if let Some(sweep) = &mut self.sweep {
            let ratio = sweep.step() as f32;
            pitch *= ratio;
            bend *= ratio;
        }
        let mut hit = 0.;
        for (j, &(ratio, level, rate)) in self.modes.iter().enumerate() {
            let hz = ratio * if j < 3 { bend } else { pitch };
            let strength = if j < 3 { body } else { strike };
            let top = j as f32 / 4.;
            let shade = 1. + top * (1.21 * color - 1.06 * damp - 0.28);
            let ring = decay(age, rate * (0.70 + damp * (0.60 + top)));
            let wave = self.phases[j].step(hz.min(19_000.)).sin() * bandwidth(hz);
            hit += wave * level * strength * shade.max(0.05) * ring;
        }
        if self.drum.noise > 0. {
            let n = self.noise.next();
            self.low += self.hp * (n - self.low);
            let cutoff = 1500. + (1. - damp) * 5500. + color * 2300.;
            let lp = 1. - (-TAU * DT * cutoff).exp();
            self.wire += lp * (n - self.low - self.wire);
            self.soft += lp * (self.wire - self.soft);
            hit += 2.1 * self.drum.noise as f32 * self.soft * decay(age, 4. + 6. * damp);
        }
        let y = hit * envelope * self.gain * vel * (0.78 + 0.22 * vel);
        frame[0] += y;
        frame[1] += y;
    }
}

/// One strike and all that carries over from frame to frame.
#[derive(Clone)]
pub(super) struct Voice {
    ring: Option<Ring>,
    skin: Option<Skin>,
}

impl Voice {
    pub(super) fn new(layer: &Layer, note: &Note, gate: usize, seed: u64, drum: Drum) -> Self {
        let vel = note.vel as f32 / 127.;
        let (kind, modes, gain, rise, high_pass) = match layer.voice.as_str() {
            "thump" => (Kind::Thump, &SKIN, 0.96, 0.0014, 550.),
            "rim" => (Kind::Rim, &WOOD, 0.76, 0.00095, 1050.),
            "tick" => (Kind::Tick, &METAL, 0.55, 0.00078, 1850.),
            _ => unreachable!("validated kit voice"),
        };
        let ring = layer.resonators.as_ref().map(|bank| {
            let shift = layer
                .resonator_key
                .map(|root| ((f64::from(note.key) - root + drum.tune_semitones) / 12.).exp2());
            Ring::new(bank, shift, Sweep::new(&drum), gate, (rise, gain), vel)
        });
        // Only replace the pitched bank. Noise keeps its original, shorter gate.
        let modes: &[Mode] = if ring.is_some() { &[] } else { modes };
        let length = (drum.decay_ms * RATE as f64 * 0.001).round() as usize;
        let release = (length / 3).min(RATE / 25);
        let skin = (ring.is_none() || drum.noise != 0.).then(|| Skin {
            kind,
            drum,
            modes,
            pitch: 440. * ((note.key as f32 - 69. + drum.tune_semitones as f32) / 12.).exp2(),
            length,
            release,
            stop: length.min(gate + release),
            hp: 1. - (-TAU * DT * high_pass).exp(),
            phases: Default::default(),
            noise: Noise(seed),
            low: 0.,
            wire: 0.,
            soft: 0.,
            // The noise does not move.
            sweep: Sweep::new(&drum).filter(|_| !modes.is_empty()),
            rise,
            gain,
            vel,
        });
        Self { ring, skin }
    }

    /// The frame after its last.
    pub(super) fn stop(&self) -> usize {
        let ring = self.ring.as_ref().map_or(0, |r| r.stop);
        ring.max(self.skin.as_ref().map_or(0, |s| s.stop))
    }

    /// Adds frame `i` of the note.
    pub(super) fn tick(&mut self, frame: &mut Stereo, i: usize, cc: f32, tone: f32) {
        if let Some(ring) = self.ring.as_mut().filter(|r| i < r.stop) {
            ring.tick(frame, i);
        }
        if let Some(skin) = self.skin.as_mut().filter(|s| i < s.stop) {
            skin.tick(frame, i, cc, tone);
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
    drum: Drum,
) {
    let mut voice = Voice::new(layer, note, gate, seed, drum);
    let tone = layer.tone as f32;
    if let Some(ring) = &mut voice.ring {
        for (i, frame) in audio.iter_mut().take(ring.stop).enumerate() {
            ring.tick(frame, i);
        }
    }
    if let Some(skin) = &mut voice.skin {
        for (i, frame) in audio.iter_mut().take(skin.stop).enumerate() {
            skin.tick(frame, i, cc[i], tone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(frequency_hz: f64, amplitude: f64, decay_ms: f64) -> Resonator {
        Resonator {
            frequency_hz,
            amplitude,
            decay_ms,
        }
    }

    fn render(bank: Vec<Resonator>, gate: usize, frames: usize, noise: f64) -> Vec<Stereo> {
        let mut layer = crate::testing::ensemble().layers.remove(0);
        layer.voice = "thump".into();
        layer.resonators = Some(bank);
        let mut drum = Drum::for_voice("thump").unwrap();
        drum.noise = noise;
        drum.decay_ms = 100.;
        let note = Note {
            beat: 0.,
            len: 1.,
            key: 37,
            vel: 127,
        };
        let mut audio = vec![[0.; 2]; frames];
        sound(&mut audio, &vec![0.; frames], &layer, &note, gate, 42, drum);
        audio
    }

    #[test]
    fn absolute_frequencies_and_t60_survive_short_drum_decay() {
        for (hz, ms) in [(250, 200), (1200, 400)] {
            let audio = render(vec![mode(hz as f64, 1., ms as f64)], RATE, RATE, 0.);
            let crossings = audio
                .windows(2)
                .filter(|w| w[0][0] <= 0. && w[1][0] > 0.)
                .count();
            assert_eq!(crossings, hz);
            // At 20 ms both tones have completed whole cycles (5 and 24).
            // A quarter cycle later the sine is +1, past the attack.
            let peak = RATE / 50 + RATE / (4 * hz);
            let expected = 0.96 * 0.001_f64.powf(peak as f64 * 1000. / (RATE * ms) as f64);
            assert!((audio[peak][0] as f64 - expected).abs() < 1e-6);
            let ratio = audio[peak + RATE * ms / 1000][0] / audio[peak][0];
            assert!((ratio - 0.001).abs() < 1e-8);
        }
    }

    #[test]
    fn independent_modes_sum_and_noise_stops_at_drum_length() {
        let gate = RATE / 2;
        let a = || mode(220., 0.7, 4000.);
        let b = || mode(731., 0.3, 500.);
        let first = render(vec![a()], gate, RATE, 0.);
        let held = render(vec![a()], RATE, RATE, 0.);
        let mid = gate + RATE / 50;
        assert!((first[mid][0] - held[mid][0] * 0.5).abs() < 1e-7);
        let second = render(vec![b()], gate, RATE, 0.);
        let noise = render(vec![mode(20., 0., 5.)], gate, RATE, 1.);
        let mixed = render(vec![a(), b()], gate, RATE, 1.);
        assert!(noise[..RATE / 10].iter().any(|s| s[0] != 0.));
        assert!(noise[RATE / 10..].iter().all(|s| s[0] == 0.));
        for i in 0..RATE {
            assert!((mixed[i][0] - (first[i][0] + second[i][0] + noise[i][0])).abs() < 5e-7);
        }
        let end = gate + RATE / 25;
        assert!(mixed[end - 1][0].abs() > 0.);
        assert!(mixed[end..].iter().all(|s| *s == [0.; 2]));
    }

    #[test]
    fn five_extreme_modes_are_finite_and_buffer_bounded() {
        let bank = || {
            (0..5)
                .map(|i| {
                    if i % 2 == 0 {
                        mode(18000., 1., 5.)
                    } else {
                        mode(20., 1., 4000.)
                    }
                })
                .collect()
        };
        let audio = render(bank(), 4 * RATE, 4 * RATE, 0.);
        assert!(
            audio
                .iter()
                .all(|s| s[0].is_finite() && s[0].abs() <= 5. && s[0] == s[1])
        );
        assert_eq!(render(bank(), 4 * RATE, 1024, 0.), audio[..1024]);
    }
}
