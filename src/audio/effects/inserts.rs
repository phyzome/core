use super::{RATE, Stereo};
use crate::control::{Cursor, Param::*};

/// Trapezoidal state-variable peaking EQ. The two integrator states stay in
/// the same coordinates across a frequency sweep (no biquad state resets).
#[derive(Clone, Default)]
pub(super) struct Bell {
    state: [[f64; 2]; 2],
}

impl Bell {
    pub(super) fn process(&mut self, input: Stereo, db: f32, hz: f32, q: f32) -> Stereo {
        let a = 10f64.powf(f64::from(db) / 40.);
        let g = (std::f64::consts::PI * f64::from(hz) / RATE as f64).tan();
        let k = 1. / (f64::from(q) * a);
        let scale = 1. / (1. + g * (g + k));
        let boost = k * (a * a - 1.);
        std::array::from_fn(|ch| {
            let [band, low] = &mut self.state[ch];
            let x = f64::from(input[ch]);
            let v = scale * (*band + g * (x - *low));
            *band = 2. * v - *band;
            *low += 2. * g * v;
            if band.abs() + low.abs() < 1e-20 {
                *band = 0.;
                *low = 0.;
            }
            // Track the input even at unity, ready for the next lift or cut.
            if db == 0. {
                input[ch]
            } else {
                (x + boost * v) as f32
            }
        })
    }
}

/// Where the pass filters are out of the way entirely.
const OPEN: [f64; 2] = [20., 20000.];
/// Ten milliseconds.
const FADE: u16 = 480;

/// A high-pass, then a low-pass, 12 dB per octave each: the same trapezoidal
/// filter as `Bell`, which stays stable while its frequency moves. Fully
/// open, each fades out of the way and gives back the exact samples.
#[derive(Clone, Default)]
pub(super) struct Pass {
    set: [f32; 3],
    /// Per filter: a1, a2, a3 and damping.
    coefficients: [[f64; 4]; 2],
    /// Per filter: how far it is faded in, 0..=FADE. None before the first frame.
    faded: Option<[u16; 2]>,
    state: [[[f64; 2]; 2]; 2],
}

impl Pass {
    pub(super) fn process(&mut self, input: Stereo, high: f32, low: f32, peak: f32) -> Stereo {
        if self.set != [high, low, peak] {
            self.set = [high, low, peak];
            // The Q runs from Butterworth to 12, as for the noise bed.
            const FLAT: f64 = std::f64::consts::FRAC_1_SQRT_2;
            let damping = 1. / (FLAT * (12. / FLAT).powf(f64::from(peak)));
            for (i, hz) in [high, low].into_iter().enumerate() {
                let g = (std::f64::consts::PI * f64::from(hz) / RATE as f64).tan();
                let a = 1. / (1. + g * (g + damping));
                self.coefficients[i] = [a, g * a, g * g * a, damping];
            }
        }
        // An open filter is left out. It comes and goes over FADE frames, however
        // fast its lane jumps, and a layer that starts filtered needs no fade.
        let wanted = [high > OPEN[0] as f32, low < OPEN[1] as f32];
        let faded = self
            .faded
            .get_or_insert(wanted.map(|w| if w { FADE } else { 0 }));
        for (f, w) in faded.iter_mut().zip(wanted) {
            *f = if w {
                (*f + 1).min(FADE)
            } else {
                f.saturating_sub(1)
            };
        }
        let shares = faded.map(|f| f64::from(f) / f64::from(FADE));
        std::array::from_fn(|ch| {
            let mut x = f64::from(input[ch]);
            let mut moved = false;
            for (i, [a1, a2, a3, damping]) in self.coefficients.into_iter().enumerate() {
                let [band, low] = &mut self.state[i][ch];
                let v3 = x - *low;
                let v1 = a1 * *band + a2 * v3;
                let v2 = *low + a2 * *band + a3 * v3;
                *band = 2. * v1 - *band;
                *low = 2. * v2 - *low;
                if band.abs() + low.abs() < 1e-20 {
                    *band = 0.;
                    *low = 0.;
                }
                // Track the input while open, ready for the next sweep.
                let share = shares[i];
                if share > 0. {
                    let wet = if i == 0 { x - damping * v1 - v2 } else { v2 };
                    x += share * (wet - x);
                    moved = true;
                }
            }
            if moved { x as f32 } else { input[ch] }
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct Compressor {
    envelope: f64,
    pub(super) max_reduction_db: f32,
}

impl Compressor {
    pub(super) fn process(&mut self, input: Stereo, controls: &Cursor) -> Stereo {
        // One linear peak follower, ahead of the hard-knee dB curve. It keeps
        // tracking during a dry passage so a wet ride doesn't restart attack.
        let level = f64::from(input[0].abs().max(input[1].abs()));
        let ms = if level > self.envelope {
            controls.get(CompAttackMs).unwrap_or(25.)
        } else {
            controls.get(CompReleaseMs).unwrap_or(180.)
        };
        let rate = -(-1000. / (RATE as f64 * f64::from(ms))).exp_m1();
        self.envelope += rate * (level - self.envelope);
        if self.envelope < 1e-20 {
            self.envelope = 0.;
        }
        let mix = controls.get(CompMix).unwrap();
        if mix == 0. {
            return input;
        }
        let ratio = controls.get(Ratio).unwrap_or(2.);
        let threshold = controls.get(ThresholdDb).unwrap_or(-18.);
        let makeup = controls.get(MakeupDb).unwrap_or(0.);
        let db = (20. * self.envelope.max(1e-20).log10()) as f32;
        let reduction = (db - threshold).max(0.) * (1. - ratio.recip());
        self.max_reduction_db = self.max_reduction_db.max(reduction);
        if makeup == reduction {
            return input;
        }
        let gain = (1. - mix) + mix * 10f32.powf((makeup - reduction) / 20.);
        input.map(|x| x * gain)
    }
}

pub(super) fn color(input: Stereo, mix: f32) -> Stereo {
    if mix == 0. {
        return input;
    }
    // Unity slope at the origin. No automatic compensation for shaved peaks.
    input.map(|x| (1. - mix) * x + mix * (3.5 * x).tanh() / 3.5)
}

/// Fewer bits and a lower sample rate together: 16 bits at the full rate near
/// zero, 4 bits at a sixteenth of it at one.
#[derive(Clone, Default)]
pub(super) struct Crush {
    held: Stereo,
    /// The part of the current hold still to run, shared by both channels.
    due: f32,
}

impl Crush {
    pub(super) fn process(&mut self, input: Stereo, amount: f32) -> Stereo {
        if amount <= 0. {
            self.due = 0.;
            return input;
        }
        if self.due <= 0. {
            // Rounding to a step with a level at zero keeps silence silent.
            let step = (12. * amount - 15.).exp2();
            self.held = input.map(|x| (x / step).round() * step);
            self.due += 1.;
        }
        self.due -= (-4. * amount).exp2();
        self.held
    }
}

/// A wavefolder with up to 18 dB of drive. A triangle at first, its corners
/// round early into a sine, which colours material too quiet to fold.
pub(super) fn fold(input: Stereo, amount: f32) -> Stereo {
    if amount <= 0. {
        return input;
    }
    // Wider than the input, so that no finite sample can overflow.
    let amount = f64::from(amount);
    let drive = (1.5 * amount * (1. + amount)).exp2();
    let round = 1. - (1. - amount).powi(3);
    input.map(|x| {
        let v = drive * f64::from(x.abs());
        let triangle = 1. - ((v + 1.) % 4. - 2.).abs();
        let sine = (std::f64::consts::FRAC_PI_2 * v).sin();
        (triangle + round * (sine - triangle)) as f32 * x.signum()
    })
}

/// Up to 24 dB of drive into a flat ceiling at full scale. The drive rises
/// faster at first, so that quiet material reaches the ceiling by the middle.
pub(super) fn hard_clip(input: Stereo, amount: f32) -> Stereo {
    if amount <= 0. {
        return input;
    }
    let drive = 10f32.powf(0.6 * amount * (3. - amount));
    input.map(|x| (drive * x).clamp(-1., 1.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bell_hits_its_center_and_survives_fast_full_range_sweeps() {
        for db in [-12., 0., 12.] {
            let mut eq = Bell::default();
            let mut peak = 0f32;
            for i in 0..4800 {
                let x = (std::f32::consts::TAU * (i % 32) as f32 / 32.).sin();
                let out = eq.process([x, 0.], db, 1500., 0.8);
                assert_eq!(out[1], 0.);
                if i > 2400 {
                    peak = peak.max(out[0].abs());
                }
            }
            assert!((20. * peak.log10() - db).abs() < 0.001);
        }
        let mut eq = Bell::default();
        for i in 0..RATE {
            let t = (i % 384) as f32 / 192.;
            let t = (1. - t).abs();
            let input = [(i as f32 * 0.03).sin(), -0.2];
            let out = eq.process(input, 24. * t - 12., 40. + 15960. * t, 6. - 5.75 * t);
            assert!(out.iter().all(|x| x.abs() < 16.));
            assert_eq!(eq.process(input, 0., 40., 6.), input);
            assert_eq!(color(input, 0.), input);
        }
        assert!(color([1.; 2], 1.)[0] < 0.3);
        assert_eq!(color([0.; 2], 1.), [0.; 2]);
    }

    #[test]
    fn compressor_links_channels_and_makeup_is_wet_only() {
        let run = |mix: f32, ratio: f32, makeup: f32, input: Stereo| {
            let mut layer = crate::testing::ensemble().layers.remove(0);
            layer.lanes = serde_json::from_value(json!([
                {"param":"comp_mix","points":[{"beat":0,"value":mix}]},
                {"param":"threshold_db","points":[{"beat":0,"value":-20}]},
                {"param":"ratio","points":[{"beat":0,"value":ratio}]},
                {"param":"makeup_db","points":[{"beat":0,"value":makeup}]},
                {"param":"comp_attack_ms","points":[{"beat":0,"value":1}]},
                {"param":"comp_release_ms","points":[{"beat":0,"value":10}]}
            ]))
            .unwrap();
            let mut controls = Cursor::new(&layer, 24000.);
            let mut comp = Compressor::default();
            let mut out = [0.; 2];
            for _ in 0..960 {
                controls.advance();
                out = comp.process(input, &controls);
            }
            let peak = comp.max_reduction_db;
            let mut recovery = [0.; 2];
            for _ in 0..480 {
                controls.advance();
                recovery = comp.process([0.01; 2], &controls);
            }
            (out, peak, recovery[0])
        };
        let input = [0.025, -1.];
        let (wet, peak, recovering) = run(1., 2., 0., input);
        assert!((peak - 10.).abs() < 0.001);
        assert!((wet[1] + 0.1f32.sqrt()).abs() < 0.0001);
        assert_eq!(wet[0], -0.025 * wet[1]);
        assert!((0.005..0.0053).contains(&recovering));
        assert_eq!(run(0., 10., 12., input).0, input);
        assert_eq!(run(1., 1., 0., input).0, input);
        assert_eq!(run(1., 10., 0., [0.05; 2]).0, [0.05; 2]);
        let parallel = run(0.5, 1., 6., input).0;
        assert!((parallel[1] + 0.5 + 0.5 * 10f32.powf(0.3)).abs() < 1e-6);
    }
}
