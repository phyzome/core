//! Clip clocks. Curves use fractions of the final output, not score beats.
use crate::model::{Clip, MotionPoint as Point, range};

fn value(points: &[Point], fallback: f64, u: f64) -> f64 {
    if points.is_empty() {
        return fallback;
    }
    let i = points.partition_point(|p| p.at <= u);
    if i == 0 {
        return points[0].value;
    }
    let a = &points[i - 1];
    let Some(b) = points.get(i) else {
        return a.value;
    };
    a.value + (b.value - a.value) * ((u - a.at) / (b.at - a.at))
}

// Mean of a linear speed ramp divided by a linear stretch ramp. Near
// constant stretch, use the series so 1 - log1p(r)/r doesn't lose its bits.
fn mean(s0: f64, s1: f64, t0: f64, t1: f64) -> f64 {
    let r = (t1 - t0) / t0;
    let (a, b) = if r.abs() < 1e-5 {
        (1. - r / 2. + r * r / 3., 0.5 - r / 3. + r * r / 4.)
    } else {
        let a = r.ln_1p() / r;
        (a, (1. - a) / r)
    };
    (s0 * a + (s1 - s0) * b) / t0
}

impl Clip {
    pub(crate) fn playback_frames(&self, frames: usize) -> usize {
        let fixed = |points: &[Point], default: f64| {
            let v = points.first().map_or(default, |p| p.value);
            points.iter().all(|p| p.value == v).then_some(v)
        };
        match (
            fixed(&self.speed_curve, self.speed),
            fixed(&self.stretch_curve, self.stretch),
        ) {
            // Preserve the tape clock for projects with no stretch setting.
            (Some(speed), Some(1.))
                if self.stretch_curve.is_empty() && self.speed_curve.is_empty() =>
            {
                (frames as f64 / speed).round() as usize
            }
            (Some(speed), Some(stretch)) => {
                // Every validated positive binary64 control in [2^-4,2^4]
                // is an exact multiple of 2^-56. Multiply by this common
                // scale before applying the frame count, so a half-frame
                // cannot be lost to an intermediate quotient or product.
                const SCALE: f64 = (1u64 << 56) as f64;
                let denominator = (speed * SCALE) as u128;
                let numerator = frames as u128 * (stretch * SCALE) as u128;
                ((numerator + denominator / 2) / denominator) as usize
            }
            _ => (frames as f64 / self.advance(1.)).round() as usize,
        }
    }
    pub(crate) fn validate_motion(&self) -> Result<(), String> {
        range("pitch", self.pitch, -48., 48.)?;
        range("formant_preservation", self.formant_preservation, 0., 1.)?;
        range("stretch", self.stretch, 1. / 16., 16.)?;
        for (name, points, lo, hi) in [
            ("pitch_curve", &self.pitch_curve, -48., 48.),
            ("stretch_curve", &self.stretch_curve, 1. / 16., 16.),
            ("speed_curve", &self.speed_curve, 1. / 16., 16.),
        ] {
            if points.is_empty() {
                continue;
            }
            if !(2..=64).contains(&points.len()) {
                return Err(format!("{name}: expected 2..=64 points or []"));
            }
            for (i, p) in points.iter().enumerate() {
                range(&format!("{name}[{i}].at"), p.at, 0., 1.)?;
                range(&format!("{name}[{i}].value"), p.value, lo, hi)?;
            }
            if points[0].at != 0.
                || points.last().unwrap().at != 1.
                || points.windows(2).any(|pair| pair[0].at >= pair[1].at)
            {
                return Err(format!("{name}: at must increase strictly from 0 to 1"));
            }
        }
        Ok(())
    }

    pub(crate) fn transformed(&self) -> bool {
        self.correction_cents.iter().any(|&v| v != 0)
            || self.pitch != 0.
            || self.stretch != 1.
            || !self.speed_curve.is_empty()
            || !self.stretch_curve.is_empty()
            || !self.pitch_curve.is_empty()
    }

    pub(crate) fn advance(&self, end: f64) -> f64 {
        if self.speed_curve.is_empty() && self.stretch_curve.is_empty() {
            return end * self.speed / self.stretch;
        }
        let speed = |u| value(&self.speed_curve, self.speed, u);
        let stretch = |u| value(&self.stretch_curve, self.stretch, u);
        let mut pos = 0.;
        let mut area = 0.;
        while pos < end {
            let mut next = end;
            for points in [&self.speed_curve, &self.stretch_curve] {
                if let Some(p) = points.get(points.partition_point(|p| p.at <= pos)) {
                    next = next.min(p.at);
                }
            }
            area += (next - pos) * mean(speed(pos), speed(next), stretch(pos), stretch(next));
            pos = next;
        }
        area
    }

    pub(crate) fn transform(&self, source: &[[f32; 2]], len: usize) -> Vec<[f32; 2]> {
        let mut out = vec![[0.; 2]; len];
        let clock = source.len() as f64 / self.advance(1.);
        let fraction = |i: usize| (i as f64 / len as f64).min(1.);
        let pitch_ratio = |i: usize| {
            if !self.correction_cents.is_empty() {
                let cents = self.correction_cents[(i.min(len - 1)) / 480];
                return (f64::from(cents) / 1200.).exp2();
            }
            (value(&self.pitch_curve, self.pitch, fraction(i)) / 12.).exp2()
        };
        let unshifted = |i: usize| {
            if !self.correction_cents.is_empty() {
                return (i as f64, 1.);
            }
            let u = fraction(i);
            let speed = value(&self.speed_curve, self.speed, u);
            (self.advance(u) * clock, speed)
        };
        crate::spectral::synthesize(source, &mut out, self.reverse, |i| {
            let (position, speed) = unshifted(i);
            (position, speed * pitch_ratio(i))
        });
        let shifting = if !self.correction_cents.is_empty() {
            self.correction_cents.iter().any(|&v| v != 0)
        } else if self.pitch_curve.is_empty() {
            self.pitch != 0.
        } else {
            self.pitch_curve.iter().any(|p| p.value != 0.)
        };
        if self.formant_preservation > 0. && shifting {
            // Compare at the same playback time and tape speed. The usual
            // forward vocal and snap paths can borrow the original directly.
            let mut aligned;
            let reference = if !self.reverse
                && self.speed == 1.
                && self.stretch == 1.
                && self.speed_curve.is_empty()
                && self.stretch_curve.is_empty()
                && source.len() == len
            {
                source
            } else {
                aligned = vec![[0.; 2]; len];
                crate::spectral::synthesize(source, &mut aligned, self.reverse, unshifted);
                &aligned
            };
            let mut corrected = vec![[0.; 2]; len];
            crate::vocal_envelope::correct_vocal_envelope(
                reference,
                &out,
                |i| pitch_ratio(i) as f32,
                self.formant_preservation as f32,
                &mut corrected,
            );
            out = corrected;
        }
        // Spectral windows overlap. Bypass at the sample, not just the
        // window centre, and blend only inside corrected cells.
        if !self.correction_cents.is_empty() {
            for (i, frame) in out.iter_mut().enumerate() {
                let cell = i / 480;
                let curve = &self.correction_cents;
                if curve[cell] == 0 {
                    *frame = source[i];
                    continue;
                }
                let mut edge = i.min(len - 1 - i);
                if cell > 0 && curve[cell - 1] == 0 {
                    edge = edge.min(i % 480);
                }
                if curve.get(cell + 1) == Some(&0) {
                    edge = edge.min(479 - i % 480);
                }
                if edge < 240 {
                    let wet = edge as f32 / 240.;
                    for (x, dry) in frame.iter_mut().zip(source[i]) {
                        *x = dry + wet * (*x - dry);
                    }
                }
            }
            return out;
        }
        // Deny discontinuities at either cut, even on a non-zero input.
        let ramp = 240.min((len / 2).max(1));
        for (i, frame) in out.iter_mut().enumerate() {
            let edge = i.min(len - 1 - i);
            if edge < ramp {
                let g = (std::f32::consts::FRAC_PI_2 * edge as f32 / ramp as f32)
                    .sin()
                    .powi(2);
                for x in frame {
                    *x *= g;
                }
            }
        }
        out
    }

    pub(crate) fn split_motion(&mut self, right: &mut Clip, u: f64) {
        for (left, right) in [
            (&mut self.speed_curve, &mut right.speed_curve),
            (&mut self.pitch_curve, &mut right.pitch_curve),
            (&mut self.stretch_curve, &mut right.stretch_curve),
        ] {
            if left.is_empty() {
                continue;
            }
            let v = value(left, 0., u);
            left.retain(|p| p.at < u);
            for p in left.iter_mut() {
                p.at /= u;
            }
            left.push(Point { at: 1., value: v });
            right.retain(|p| p.at > u);
            for p in right.iter_mut() {
                p.at = (p.at - u) / (1. - u);
            }
            right.insert(0, Point { at: 0., value: v });
        }
    }
}

#[test]
fn snap_bypasses_dry_samples_even_inside_overlapping_windows() {
    let mut clip: Clip = serde_json::from_value(serde_json::json!({
        "source":"a".repeat(64),"converted":"b".repeat(64),"start":0,"to":0.055,
        "correction_cents":[0,-150,0,150,150,0]
    }))
    .unwrap();
    let input: Vec<_> = (0..2640)
        .map(|i| {
            let x = (i as f32 * 0.053).sin();
            [x, -0.4 * x]
        })
        .collect();
    let plain = clip.transform(&input, input.len());
    clip.formant_preservation = 1.;
    let preserved = clip.transform(&input, input.len());
    for output in [&plain, &preserved] {
        for range in [0..480, 960..1440, 2400..2640] {
            assert_eq!(input[range.clone()], output[range]);
        }
        assert_ne!(input[1500..2300], output[1500..2300]);
    }
    assert!(plain != preserved);
}

#[test]
fn formant_preservation_respects_pitch_override_and_playback_clock() {
    let mut clip: Clip = serde_json::from_value(serde_json::json!({
        "source":"a".repeat(64),"converted":"b".repeat(64),"start":0,"to":0.25,
        "pitch":12,"reverse":true,"stretch":1.25,
        "pitch_curve":[{"at":0,"value":0},{"at":1,"value":0}]
    }))
    .unwrap();
    let input: Vec<_> = (0..12000)
        .map(|i| [(i as f32 * 0.05).sin() * 0.1; 2])
        .collect();
    let len = clip.playback_frames(input.len());
    let plain = clip.transform(&input, len);
    clip.formant_preservation = 0.75;
    assert!(plain == clip.transform(&input, len));
    clip.pitch_curve[1].value = -7.;
    let corrected = clip.transform(&input, len);
    assert_eq!(corrected.len(), 15000);
    assert!(corrected.iter().flatten().all(|x| x.is_finite()));
    clip.formant_preservation = 0.;
    assert!(corrected != clip.transform(&input, len));
}

#[test]
fn integrated_ramps_have_closed_form_lengths() {
    assert_eq!(mean(1., 3., 1., 1.), 2.);
    assert!((mean(1., 1., 1., 2.) - 2f64.ln()).abs() < 1e-12);
    assert!((mean(16., 0.0625, 16., 0.0625) - 1.).abs() < 1e-12);
    assert!((mean(1., 1., 1., 1. + 1e-12) - 1.).abs() < 1e-11);
}

#[test]
fn fixed_half_frame_rounds_up_and_pitch_does_not_change_timing() {
    let mut clip: Clip = serde_json::from_value(serde_json::json!({
        "source":"a".repeat(64),"converted":"b".repeat(64),"start":0,"to":7007./48000.,
        "speed":7,"stretch":12.5
    }))
    .unwrap();
    assert_eq!(clip.bounds(0.).3, 12513);
    clip.speed = 2.6;
    clip.stretch = 1.3;
    assert_eq!(clip.playback_frames(7), 4);
    clip.stretch = 1.3f64.next_down();
    assert_eq!(clip.playback_frames(7), 3);
    clip.stretch = 1.3f64.next_up();
    assert_eq!(clip.playback_frames(7), 4);
    clip.speed = 7.;
    clip.stretch = 12.5;
    clip.pitch_curve = vec![
        Point {
            at: 0.,
            value: -48.,
        },
        Point { at: 1., value: 48. },
    ];
    clip.stretch_curve = vec![
        Point {
            at: 0.,
            value: 12.5,
        },
        Point {
            at: 1.,
            value: 12.5,
        },
    ];
    assert_eq!(clip.bounds(0.).3, 12513);
}

#[test]
fn noncoincident_curves_match_independent_midpoint_integration() {
    let clip: Clip = serde_json::from_value(serde_json::json!({
        "source":"a".repeat(64),"converted":"b".repeat(64),"start":0,"to":1,
        "speed_curve":[{"at":0,"value":0.25},{"at":0.27,"value":1.9},{"at":1,"value":0.9}],
        "stretch_curve":[{"at":0,"value":1.5},{"at":0.78,"value":0.8},{"at":1,"value":2}],
        "pitch_curve":[{"at":0,"value":2},{"at":0.5,"value":-7},{"at":1,"value":11}]
    }))
    .unwrap();
    let n = 100000;
    let mean = (0..n)
        .map(|i| {
            let u = (i as f64 + 0.5) / n as f64;
            let speed = if u < 0.27 {
                0.25 + 1.65 * u / 0.27
            } else {
                1.9 - (u - 0.27) / 0.73
            };
            let stretch = if u < 0.78 {
                1.5 - 0.7 * u / 0.78
            } else {
                0.8 + 1.2 * (u - 0.78) / 0.22
            };
            speed / stretch
        })
        .sum::<f64>()
        / n as f64;
    assert!((clip.advance(1.) - mean).abs() < 1e-9);
    assert_eq!(clip.bounds(0.).3, (48000. / mean).round() as usize);
}
