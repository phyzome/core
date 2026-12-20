//! Single-impact drums. A small bank of pitched modes and a separately
//! gated, filtered noise component; no delayed copies of the excitation.
use super::{DT, Layer, Noise, Note, Phase, RATE, Stereo, bandwidth, decay, smooth};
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

fn resonators(
    audio: &mut [Stereo],
    bank: &[Resonator],
    gate: usize,
    rise: f32,
    gain: f32,
    vel: f32,
) {
    let release = RATE / 25;
    let stop = gate + release;
    // Absolute phase from sample time; the amplitude falls to 0.001 at T60.
    let mut modes = [(0., 0., 0.); crate::model::MAX_RESONATORS];
    let modes = &mut modes[..bank.len()];
    for (mode, spec) in modes.iter_mut().zip(bank) {
        *mode = (
            std::f64::consts::TAU * spec.frequency_hz / RATE as f64,
            spec.amplitude,
            (-3. * std::f64::consts::LN_10 * 1000. / (spec.decay_ms * RATE as f64)).exp(),
        );
    }
    for (i, frame) in audio.iter_mut().take(stop).enumerate() {
        let mut hit = 0.;
        for (step, amplitude, fall) in &mut *modes {
            if *amplitude >= f32::MIN_POSITIVE as f64 {
                hit += (*step * i as f64).sin() * *amplitude;
                *amplitude *= *fall;
            }
        }
        let envelope = smooth(i as f32 * DT / rise) * smooth((stop - i) as f32 / release as f32);
        let y = hit as f32 * envelope * gain * vel * (0.78 + 0.22 * vel);
        frame[0] += y;
        frame[1] += y;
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
    let vel = note.vel as f32 / 127.;
    let pitch = 440. * ((note.key as f32 - 69. + drum.tune_semitones as f32) / 12.).exp2();
    let damp = drum.damping as f32;
    let strike = drum.strike as f32;
    let body = drum.body as f32;
    let length = (drum.decay_ms * RATE as f64 * 0.001).round() as usize;
    let (modes, gain, rise, high_pass) = match layer.voice.as_str() {
        "thump" => (SKIN, 0.96, 0.0014, 550.),
        "rim" => (WOOD, 0.76, 0.00095, 1050.),
        "tick" => (METAL, 0.55, 0.00078, 1850.),
        _ => unreachable!("validated kit voice"),
    };
    // Only replace the pitched bank. Noise keeps its original, shorter gate.
    let modes: &[Mode] = if let Some(bank) = &layer.resonators {
        resonators(audio, bank, gate, rise, gain, vel);
        if drum.noise == 0. {
            return;
        }
        &[]
    } else {
        &modes
    };
    let hp = 1. - (-TAU * DT * high_pass).exp();
    let mut phases = [(); 5].map(|_| Phase::default());
    let mut noise = Noise(seed);
    let (mut low, mut wire, mut soft) = (0., 0., 0.);
    let release = (length / 3).min(RATE / 25);
    let stop = length.min(gate + release);
    for (i, frame) in audio.iter_mut().take(stop).enumerate() {
        let t = i as f32 * DT;
        let age = i as f32 / length as f32;
        let color = 0.51 * layer.tone as f32 + 0.36 * cc[i] + 0.13 * vel;
        let envelope = smooth(t / rise) * smooth((stop - i) as f32 / release as f32);
        let bend = match layer.voice.as_str() {
            "thump" => {
                pitch * (1. + 1.45 * decay(t, 52.))
                    + strike * (350. + 750. * color) * decay(t, 480.)
            }
            "rim" => pitch * (1. + 0.13 * strike * decay(t, 115.)),
            _ => pitch,
        };
        let mut hit = 0.;
        for (j, &(ratio, level, rate)) in modes.iter().enumerate() {
            let hz = ratio * if j < 3 { bend } else { pitch };
            let strength = if j < 3 { body } else { strike };
            let top = j as f32 / 4.;
            let shade = 1. + top * (1.21 * color - 1.06 * damp - 0.28);
            let ring = decay(age, rate * (0.70 + damp * (0.60 + top)));
            let wave = phases[j].step(hz.min(19_000.)).sin() * bandwidth(hz);
            hit += wave * level * strength * shade.max(0.05) * ring;
        }
        if drum.noise > 0. {
            let n = noise.next();
            low += hp * (n - low);
            let cutoff = 1500. + (1. - damp) * 5500. + color * 2300.;
            let lp = 1. - (-TAU * DT * cutoff).exp();
            wire += lp * (n - low - wire);
            soft += lp * (wire - soft);
            hit += 2.1 * drum.noise as f32 * soft * decay(age, 4. + 6. * damp);
        }
        let y = hit * envelope * gain * vel * (0.78 + 0.22 * vel);
        frame[0] += y;
        frame[1] += y;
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
