//! The oscillator when `osc_wave` or a pulse width is in use. A layer with
//! neither never comes here.
use super::{DT, Osc, ramp, smooth};
use crate::model::OscWave;
use std::f32::consts::{PI, TAU};

// Each shape sits near the loudness of the saw it stands in for.
const PULSE_LEVEL: f32 = 0.65;
const SINE_LEVEL: f32 = 0.8;

// The two corners, rounded over a sample each side (polyBLAMP). It keeps no
// state, so a bend can't leave an offset or change the height.
fn triangle(p: f32, step: f32) -> f32 {
    let x = 1. - 4. * (p - 0.5).abs();
    let (low, high) = (p.min(1. - p), (p - 0.5).abs());
    let round = |distance: f32| 8. / 6. * step * (1. - distance / step).powi(3);
    if low < step {
        x + round(low)
    } else if high < step {
        x - round(high)
    } else {
        x
    }
}

impl Osc {
    /// The chosen shape or, by default, the voice's own saw and pulse. `pulse`,
    /// `width` and `depth` are those of `shaped`; only the pulse shape has the
    /// other edge at full strength.
    #[inline(never)]
    pub(super) fn chosen(
        &mut self,
        shape: OscWave,
        pitch: f32,
        t: f32,
        pulse: f32,
        width: f32,
        depth: f32,
    ) -> f32 {
        let drift = (t * self.rate + self.offset).sin();
        let step = pitch * DT * (1. + self.drift * drift);
        self.phase = (self.phase + step).fract();
        // Neither sway nor PWM may carry the edge past either end, where the
        // pulse would fall silent and come back inverted.
        let shift = (width + depth * drift).clamp(0.05, 0.95);
        // A moving edge runs ahead of the carrier or behind it, even
        // backwards. Round it by the speed it really travels.
        let mut other = || {
            let last = self.last_edge.replace((shift, depth));
            let speed = last.map_or(step, |(last, _)| (step + (shift - last)).abs());
            ramp((self.phase + shift).fract(), speed)
        };
        let x = match shape {
            OscWave::Sine => return SINE_LEVEL * (self.phase * TAU).sin(),
            OscWave::Triangle => triangle(self.phase, step),
            OscWave::Pulse => PULSE_LEVEL * (ramp(self.phase, step) - other()),
            OscWave::Default if pulse != 0. => ramp(self.phase, step) - pulse * other(),
            OscWave::Default | OscWave::Saw => ramp(self.phase, step),
        };
        if pitch <= 3800. {
            return x;
        }
        // Where the harmonics would fold, only the shape's fundamental is left.
        let angle = self.phase * TAU;
        let fundamental = match shape {
            OscWave::Pulse => PULSE_LEVEL * -2. / PI * (angle.sin() - (angle + shift * TAU).sin()),
            OscWave::Triangle => -8. / (PI * PI) * angle.cos(),
            OscWave::Default => -0.73 * angle.sin(),
            _ => -2. / PI * angle.sin(),
        };
        x + smooth((pitch - 3800.) / 2600.) * (fundamental - x)
    }
}
