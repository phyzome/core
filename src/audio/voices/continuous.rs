use super::{Noise, RATE};
use crate::model::{Continuous, NoiseColor};

#[derive(Clone)]
pub(crate) struct Generator {
    noise: Noise,
    color: NoiseColor,
    pink: [f32; 7],
    brown: f32,
    low: Pole,
    peak: Peak,
    high: Pole,
}

impl Generator {
    pub(crate) fn new(p: Continuous) -> Self {
        Self::seeded(p.seed, p.color)
    }

    fn seeded(seed: u32, color: NoiseColor) -> Self {
        Self {
            noise: Noise(u64::from(seed)),
            color,
            pink: [0.; 7],
            brown: 0.,
            low: Pole::default(),
            peak: Peak::default(),
            high: Pole::default(),
        }
    }

    #[cfg(test)]
    fn next(&mut self, lowpass_hz: f32, highpass_hz: f32) -> f32 {
        self.filtered(lowpass_hz, highpass_hz, 0., [1.; 2])
    }

    pub(super) fn filtered(
        &mut self,
        lowpass_hz: f32,
        highpass_hz: f32,
        resonance: f32,
        wet: [f32; 2],
    ) -> f32 {
        let white = self.noise.next();
        // Similar RMS across colours, with headroom for filter transients.
        let sample = match self.color {
            NoiseColor::White => 0.3 * white,
            NoiseColor::Pink => {
                // Paul Kellet's pinking filter: parallel poles plus direct and delayed white.
                let b = &mut self.pink;
                b[0] = 0.99886 * b[0] + 0.0555179 * white;
                b[1] = 0.99332 * b[1] + 0.0750759 * white;
                b[2] = 0.96900 * b[2] + 0.153_852 * white;
                b[3] = 0.86650 * b[3] + 0.3104856 * white;
                b[4] = 0.55000 * b[4] + 0.5329522 * white;
                b[5] = -0.7616 * b[5] - 0.0168980 * white;
                let pink = b.iter().sum::<f32>() + 0.5362 * white;
                b[6] = 0.115926 * white;
                0.085 * pink
            }
            NoiseColor::Brown => {
                // Leak below ~15 Hz at 48 kHz so the random walk cannot drift indefinitely.
                self.brown = 0.998 * self.brown + 0.018 * white;
                self.brown
            }
        };
        let mut low = self.low.lowpass(sample, lowpass_hz, sample);
        if resonance > 0. && lowpass_hz > 0. {
            // The share of the noise's power about the cutoff, which the peak
            // lifts: all of it for white, less the more lies in the bass.
            let share = match self.color {
                NoiseColor::White => 1.,
                NoiseColor::Pink => 0.2,
                NoiseColor::Brown => 15. / (15. + lowpass_hz),
            };
            let peaked = self.peak.lowpass(sample, lowpass_hz, resonance, share);
            // The first quarter fades the two-pole filter in over the one-pole.
            low += (4. * resonance).min(1.) * (peaked - low);
        } else {
            self.peak.rest(low);
        }
        let low = sample * (1. - wet[0]) + low * wet[0];
        (low - wet[1] * self.high.lowpass(low, highpass_hz, 0.)).clamp(-1., 1.)
    }
}

#[derive(Clone, Default)]
struct Pole {
    hz: f32,
    gain: f32,
    state: f32,
}

impl Pole {
    // Trapezoidal integrator. Even under automation the state multiplier
    // 1 - 2*gain stays inside the unit circle for positive cutoffs below Nyquist.
    fn lowpass(&mut self, x: f32, hz: f32, bypass: f32) -> f32 {
        if hz == 0. {
            self.state = bypass;
            return bypass;
        }
        if hz != self.hz {
            let g = (std::f32::consts::PI / RATE as f32 * hz).tan();
            self.gain = g / (1. + g);
            self.hz = hz;
        }
        let delta = (x - self.state) * self.gain;
        let y = self.state + delta;
        self.state += 2. * delta;
        y
    }
}

/// The resonant low-pass: a trapezoidal state-variable filter, which stays
/// stable while its cutoff moves. Its Q runs from Butterworth to 12.
#[derive(Clone, Default)]
struct Peak {
    set: [f32; 2],
    coefficients: [f32; 4],
    state: [f32; 2],
}

impl Peak {
    fn lowpass(&mut self, x: f32, hz: f32, resonance: f32, share: f32) -> f32 {
        const FLAT: f32 = std::f32::consts::FRAC_1_SQRT_2;
        if self.set != [hz, resonance] {
            self.set = [hz, resonance];
            let q = FLAT * (12. / FLAT).powf(resonance);
            let g = (std::f32::consts::PI / RATE as f32 * hz).tan();
            let a = 1. / (1. + g * (g + 1. / q));
            // Turned down by what the peak adds: the bed keeps about the same
            // power and stays clear of the clamp.
            let power = 1. + share * (q / FLAT - 1.);
            self.coefficients = [a, g * a, g * g * a, power.sqrt().recip()];
        }
        let [a1, a2, a3, gain] = self.coefficients;
        let [band, low] = self.state;
        let v3 = gain * x - low;
        let v1 = a1 * band + a2 * v3;
        let v2 = low + a2 * band + a3 * v3;
        self.state = [2. * v1 - band, 2. * v2 - low];
        v2
    }

    // Follow the one-pole while unused, to start from the level it is at.
    fn rest(&mut self, low: f32) {
        self.state = [0., low];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    // Average Hann-windowed Goertzel power at octave-spaced frequencies
    // (bins 8..512, i.e. 93.75 Hz to 6 kHz at 48 kHz), then fit dB vs octave.
    fn slope(color: NoiseColor) -> f64 {
        const N: usize = 4096;
        let mut source = Generator::seeded(12345, color);
        let window: Vec<_> = (0..N)
            .map(|i| 0.5 - 0.5 * (TAU * i as f64 / N as f64).cos())
            .collect();
        let mut power = [0.0_f64; 7];
        for _ in 0..256 {
            let block: Vec<_> = window
                .iter()
                .map(|w| w * f64::from(source.next(0., 0.)))
                .collect();
            for (octave, sum) in power.iter_mut().enumerate() {
                let c = 2. * (TAU * (8 << octave) as f64 / N as f64).cos();
                let (mut a, mut b) = (0., 0.);
                for &x in &block {
                    (a, b) = (x + c * a - b, a);
                }
                *sum += a * a + b * b - c * a * b;
            }
        }
        power
            .iter()
            .enumerate()
            .map(|(i, p)| (i as f64 - 3.) * 10. * p.log10())
            .sum::<f64>()
            / 28.
    }

    #[test]
    fn pink_and_brown_bypass_edges_follow_a_four_ms_crossfade() {
        use super::super::Bed;
        use crate::control::{Cursor, Param};
        const BEAT: usize = 24000;
        for color in ["pink", "brown"] {
            for param in [Param::NoiseLowpassHz, Param::NoiseHighpassHz] {
                let mut layer = crate::testing::score("analog").layers.remove(0);
                layer.continuous = Some(
                    serde_json::from_value(serde_json::json!({
                        "color":color,"seed":42
                    }))
                    .unwrap(),
                );
                layer.lanes = serde_json::from_value(serde_json::json!([{
                    "param":param,"points":[{"beat":0,"value":0,"curve":"hold"},
                    {"beat":1,"value":300,"curve":"hold"},{"beat":2,"value":0}]
                }]))
                .unwrap();
                let mut cursor = Cursor::new(&layer, BEAT as f64);
                let mut bed = Bed::new(&layer, 10 * RATE).unwrap();
                let mut dry = bed.source.clone();
                let mut wet = dry.clone();
                let mut prev = 0.;
                let mut prev_ref = 0.;
                let mut step_error = 0_f32;
                let mut energy = [0_f32; 2];
                for i in 0..=2 * BEAT + 192 {
                    cursor.advance();
                    let mut frame = [0.; 2];
                    bed.tick(&mut frame, i, &cursor);
                    let x = dry.next(0., 0.);
                    let y = match (i >= BEAT, param) {
                        (false, _) => wet.next(0., 0.),
                        (_, Param::NoiseLowpassHz) => wet.next(300., 0.),
                        _ => wet.next(0., 300.),
                    };
                    if i < BEAT - 1 {
                        continue;
                    }
                    let mix = ((i + 1).saturating_sub(BEAT).min(192)
                        - (i + 1).saturating_sub(2 * BEAT).min(192))
                        as f32
                        / 192.;
                    let expected = x * (1. - mix) + y * mix;
                    if i >= BEAT && i % BEAT <= 192 {
                        // Subtract the natural noise step, not a silence threshold.
                        step_error =
                            step_error.max(((frame[0] - prev) - (expected - prev_ref)).abs());
                        energy[0] += frame[0].powi(2);
                        energy[1] += expected.powi(2);
                    }
                    prev = frame[0];
                    prev_ref = expected;
                }
                println!("{color} {param:?}: excess step {step_error}, energy {energy:?}");
                assert!(step_error < 1e-6 && (energy[0] - energy[1]).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn either_filter_can_run_alone() {
        let mut dry = Generator::seeded(42, NoiseColor::White);
        let mut low = dry.clone();
        let mut high = dry.clone();
        for _ in 0..4096 {
            let x = dry.next(0., 0.);
            let l = low.next(1200., 0.);
            let h = high.next(0., 1200.);
            assert!((l + h - x).abs() < 1e-6);
        }
    }

    #[test]
    fn measured_spectral_slopes() {
        for (name, color, target) in [
            ("white", NoiseColor::White, 0.),
            ("pink", NoiseColor::Pink, -3.),
            ("brown", NoiseColor::Brown, -6.),
        ] {
            let measured = slope(color);
            println!("{name}: {measured:.3} dB/oct");
            assert!((measured - target).abs() < 0.4, "{name}: {measured}");
        }
    }

    #[test]
    fn automation_is_bounded_repeatable_and_bypasses_independently() {
        for color in [NoiseColor::White, NoiseColor::Pink, NoiseColor::Brown] {
            let mut filtered = Generator::seeded(0, color);
            let mut repeat = Generator::seeded(0, color);
            let mut dry = Generator::seeded(0, color);
            let mut energy = 0.;
            for i in 0..100_000 {
                let sweep = (i % 20001) as f32;
                let (lp, hp) = match i % 8 {
                    0 => (0., 0.),
                    1 => (0., 20000.),
                    2 => (20000., 0.),
                    3 => (0.001, 20000.),
                    _ => (sweep, 20000. - sweep),
                };
                let x = dry.next(0., 0.);
                let y = filtered.next(lp, hp);
                assert_eq!(y, repeat.next(lp, hp));
                assert!(y.abs() <= 1.);
                assert!(filtered.low.state.abs() < 10. && filtered.high.state.abs() < 10.);
                if lp == 0. && hp == 0. {
                    assert_eq!(x, y);
                }
                energy += y * y;
            }
            assert!(energy > 1.);
        }
    }
}
