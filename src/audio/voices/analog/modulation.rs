//! Parallel sine operators. Synthesize only the wanted sidebands, not
//! products of a wideband oscillator which would fold before filtering.
use super::{RATE, smooth};
use crate::control::{Cursor, Param};
use std::f64::consts::TAU;

#[derive(Clone, Default)]
pub(super) struct Settings {
    enabled: bool,
    ratio: f32,
    am: f32,
    ring: f32,
    index: f32,
    weights: [f32; 9],
}

impl Settings {
    pub(super) fn update(&mut self, cursor: &Cursor) {
        let am = cursor.get(Param::AmDepth);
        let ring = cursor.get(Param::RingMix);
        let fm = cursor.get(Param::FmIndex);
        self.enabled = am.is_some() || ring.is_some() || fm.is_some();
        self.ratio = cursor.get(Param::ModRatio).unwrap_or(2.);
        self.am = am.unwrap_or_default();
        self.ring = ring.unwrap_or_default();
        self.set_index(fm.unwrap_or_default());
    }

    fn set_index(&mut self, index: f32) {
        if self.index == index {
            return;
        }
        self.index = index;
        // J_n(index), shared across the layer. With x=index/2 <= 1
        // the alternating series remainder is bounded by 1/(9!)².
        let x = f64::from(index) * 0.5;
        let mut leading = 1.;
        for (n, weight) in self.weights.iter_mut().enumerate() {
            let mut term = leading;
            let mut sum = term;
            for k in 1..=8 {
                term *= -x * x / (k * (n + k)) as f64;
                sum += term;
            }
            *weight = sum as f32;
            leading *= x / (n + 1) as f64;
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Operator {
    carrier: f64,
    modulator: f64,
}

fn pass(hz: f32) -> f32 {
    smooth((22_000. - hz.abs()) / 4000.)
}

impl Operator {
    pub(super) fn tick(&mut self, hz: f32, s: &Settings) -> Option<(f32, f32)> {
        if !s.enabled {
            return None;
        }
        let rate = (hz * s.ratio).min(20_000.);
        self.carrier = (self.carrier + f64::from(hz) / RATE as f64).fract();
        self.modulator = (self.modulator + f64::from(rate) / RATE as f64).fract();
        let fm = s.index.min(1.);
        let mix = s.am + s.ring + fm;
        if mix == 0. {
            return None;
        }
        let (carrier, cos) = (TAU * self.carrier).sin_cos();
        let (ms, mc) = (TAU * self.modulator).sin_cos();
        let (mut sn, mut cn) = (ms, mc);
        let am = s.am / (1. + s.am);
        let mut sample = carrier as f32 * (am + fm * s.weights[0]);
        // sin(c + I sin m) = sum J_n(I) sin(c + n m).
        // J_-n = (-1)^n J_n. Omitted orders contribute < 6e-6
        // in amplitude. AM and ring reuse the first pair with even sign.
        for n in 1..s.weights.len() {
            let offset = n as f32 * rate;
            if offset - hz >= 22_000. {
                break;
            }
            let plus = (carrier * cn + cos * sn) as f32 * pass(hz + offset);
            let minus = (carrier * cn - cos * sn) as f32 * pass(hz - offset);
            if n == 1 {
                sample += 0.5 * (am * s.am + s.ring) * (plus + minus);
                if fm == 0. {
                    break;
                }
            }
            let pair = if n % 2 == 0 {
                plus + minus
            } else {
                plus - minus
            };
            sample += fm * s.weights[n] * pair;
            (sn, cn) = (sn * mc + cn * ms, cn * mc - sn * ms);
        }
        Some((mix.min(1.), sample / mix.max(1.)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_am_and_combined_peak_bounds() {
        for depth in [0.25, 0.5, 0.75] {
            let mut op = Operator::default();
            let mut s = Settings {
                enabled: true,
                ratio: 12.,
                am: depth,
                ..Settings::default()
            };
            for i in 1..=480 {
                let c = TAU * i as f64 / 48.;
                let d = f64::from(depth);
                let expected = d * c.sin() * (1. + d * (12. * c).cos()) / (1. + d);
                let (mix, sample) = op.tick(1000., &s).unwrap();
                assert_eq!(mix, depth);
                assert!((f64::from(sample) - expected).abs() < 1e-6);
            }
            s.set_index(2.);
            s.ring = 1.;
            for hz in [1000., 1500., 1600., 2000., 16000.] {
                for _ in 0..480 {
                    let (mix, sample) = op.tick(hz, &s).unwrap();
                    assert_eq!(mix, 1.);
                    assert!(sample.abs() < 4.44);
                }
            }
        }
    }

    #[test]
    fn fm_matches_in_band_phase_and_frequency_law() {
        let mut op = Operator::default();
        let mut s = Settings {
            enabled: true,
            ratio: 3.,
            ..Settings::default()
        };
        s.set_index(2.);
        for i in 1..=RATE {
            let phase = TAU * 440. * i as f64 / RATE as f64;
            let expected = (phase + 2. * (3. * phase).sin()).sin();
            assert!((f64::from(op.tick(440., &s).unwrap().1) - expected).abs() < 7e-6);
        }
    }

    #[test]
    fn full_ratio_products_and_intermediate_blends_follow_the_time_domain_law() {
        let mut op = Operator::default();
        let mut s = Settings {
            enabled: true,
            ratio: 16.,
            am: 0.5,
            ring: 0.75,
            ..Settings::default()
        };
        // 1 kHz carrier, 16 kHz modulator: both sidebands fit unattenuated.
        for i in 1..=RATE {
            let phase = TAU * 1000. * i as f64 / RATE as f64;
            let m = (16. * phase).cos();
            let am = phase.sin() * (1. + 0.5 * m) / 1.5;
            let ring = phase.sin() * m;
            let (blend, sample) = op.tick(1000., &s).unwrap();
            assert_eq!(blend, 1.);
            assert!((f64::from(sample) - (0.5 * am + 0.75 * ring) / 1.25).abs() < 1e-6);
        }
        s.am = 0.;
        s.ring = 0.;
        assert!(op.tick(1000., &s).is_none());
    }

    #[test]
    fn signed_partial_residual_across_taper_and_ratio_ramp() {
        // Independent J_n(2) table, direct signed angles (no recurrence).
        const J: [f64; 9] = [
            0.2238907791,
            0.5767248078,
            0.3528340286,
            0.1289432495,
            0.0339957198,
            0.0070396298,
            0.0012024290,
            0.0001749441,
            0.0000221796,
        ];
        const N: usize = 2048;
        for (am, ring, index) in [(1., 0., 0.), (0., 1., 0.), (0., 0., 2.)] {
            let mut s = Settings {
                enabled: true,
                am,
                ring,
                ..Settings::default()
            };
            s.set_index(index);
            let mut worst = 0_f64;
            let mut peak = 0_f32;
            for hz in [440., 1250., 4000., 5000., 11900., 16000.] {
                // 4 kHz x (1 + 4) parks the upper sideband at half gain.
                for ratio in [Some(0.25), Some(3.5), Some(4.), Some(8.), Some(16.), None] {
                    let mut op = Operator::default();
                    let (mut c, mut m, mut energy) = (0., 0., 0.);
                    for i in 0..N {
                        s.ratio = ratio.unwrap_or(0.25 + 15.75 * i as f32 / (N - 1) as f32);
                        let (mix, sample) = op.tick(hz, &s).unwrap();
                        assert_eq!(mix, 1.);
                        peak = peak.max(sample.abs());
                        let f = f64::from(hz);
                        let rate = f64::from(hz * s.ratio).min(20000.);
                        c += TAU * f / RATE as f64;
                        m += TAU * rate / RATE as f64;
                        let partial = |n: i32| {
                            let freq = (f + f64::from(n) * rate).abs();
                            let x = ((freq - 18000.) / 4000.).clamp(0., 1.);
                            (c + f64::from(n) * m).sin() * (1. - x * x * (3. - 2. * x))
                        };
                        let expected = if index > 0. {
                            (-8_i32..=8)
                                .map(|n| {
                                    let sign = if n < 0 && n % 2 != 0 { -1. } else { 1. };
                                    sign * J[n.unsigned_abs() as usize] * partial(n)
                                })
                                .sum()
                        } else {
                            let pair = partial(-1) + partial(1);
                            if ring > 0. {
                                0.5 * pair
                            } else {
                                0.5 * partial(0) + 0.25 * pair
                            }
                        };
                        energy += (f64::from(sample) - expected).powi(2);
                    }
                    let rms = (energy / N as f64).sqrt();
                    assert!(rms < 1e-6, "{hz} {ratio:?} rms={rms}");
                    worst = worst.max(rms);
                }
            }
            println!("am={am} ring={ring} index={index} worst RMS={worst:e} peak={peak}");
            assert!(peak > 0.5 && peak < 2.5);
        }
    }

    #[test]
    fn high_ratio_folded_bins_are_suppressed_not_the_wanted_sidebands() {
        for (mode, am, ring, index, hz, wanted, folded, gain) in [
            ("am", 1., 0., 0., 5000., 15000., 23000., 0.25),
            ("ring", 0., 1., 0., 5000., 15000., 23000., 0.5),
            ("fm", 0., 0., 2., 1100., 16500., 11700., 0.576725),
        ] {
            let mut op = Operator::default();
            let mut s = Settings {
                enabled: true,
                ratio: 16.,
                am,
                ring,
                ..Settings::default()
            };
            s.set_index(index);
            let signal: Vec<_> = (0..RATE).map(|_| op.tick(hz, &s).unwrap().1).collect();
            let bin = |freq: f64| {
                let (mut a, mut b) = (0., 0.);
                for (i, &v) in signal.iter().enumerate() {
                    let (sin, cos) = (TAU * i as f64 * freq / RATE as f64).sin_cos();
                    a += sin * f64::from(v);
                    b += cos * f64::from(v);
                }
                2. * a.hypot(b) / RATE as f64
            };
            let side = bin(wanted);
            assert!((side - gain).abs() < 1e-5);
            let alias = bin(folded);
            println!(
                "{mode} requested=16 wanted {wanted} Hz={side:.7} folded {folded} Hz={alias:e}"
            );
            assert!(alias < 1e-6);
        }
    }
}
