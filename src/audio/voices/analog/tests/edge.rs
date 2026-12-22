//! The moving pulse edge, against a pulse drawn 32 times finer and brought
//! down by a long filter: what an edge without its own smoothing gets wrong.
use super::*;
use crate::model::OscWave;
use std::f64::consts::{PI, TAU as TURN};

const FINE: usize = 32;
const SPAN: usize = 9_600;

type Width = fn(f64) -> f64;

/// A pulse of a moving width, both edges ideal, at the level of `chosen`.
fn drawn(hz: f64, start: f64, width: impl Fn(f64) -> f64) -> Vec<f32> {
    let reach = 16 * FINE;
    let kernel: Vec<f64> = (0..=2 * reach)
        .map(|i| {
            let x = (i as f64 - reach as f64) / FINE as f64;
            let sinc = if x == 0. {
                1.
            } else {
                (PI * 0.8 * x).sin() / (PI * 0.8 * x)
            };
            let w = PI * i as f64 / reach as f64;
            sinc * (0.42 - 0.5 * w.cos() + 0.08 * (2. * w).cos())
        })
        .collect();
    let total: f64 = kernel.iter().sum();
    let fine: Vec<f64> = (0..SPAN * FINE + 2 * reach)
        .map(|i| {
            let n = (i as f64 - reach as f64) / FINE as f64;
            let p = start + hz * (n + 1.) / RATE as f64;
            2. * (p.rem_euclid(1.) - (p + width(n)).rem_euclid(1.))
        })
        .collect();
    (0..SPAN)
        .map(|n| {
            let x = &fine[n * FINE..=n * FINE + 2 * reach];
            let sum: f64 = x.iter().zip(&kernel).map(|(x, k)| x * k).sum();
            (0.65 * sum / total) as f32
        })
        .collect()
}

/// What differs under about 6 kHz, against what is there, in dB.
fn error(found: &[f32], wanted: &[f32]) -> f64 {
    let g = (std::f32::consts::PI * DT * 6_000.).tan();
    let low = |x: Vec<f32>| {
        let mut filters = [LowPass::default(); 2];
        let y = x.into_iter().map(move |x| {
            let once = filters[0].tick(x, g, 1.4);
            f64::from(filters[1].tick(once, g, 1.4)).powi(2)
        });
        y.skip(480).sum::<f64>()
    };
    let off = found.iter().zip(wanted).map(|(a, b)| a - b).collect();
    10. * (low(off) / low(wanted.to_vec())).log10()
}

/// The widths that move fastest: an LFO, two of them, a square LFO's jumps
/// and a lane's 4 ms from end to end and back.
fn movements() -> [(&'static str, Width); 4] {
    fn turn(n: f64, hz: f64) -> f64 {
        TURN * n * hz / RATE as f64
    }
    [
        ("one LFO", |n| 0.5 + 0.45 * turn(n, 12.).sin()),
        ("two LFOs", |n| {
            (0.5 + 0.9 * turn(n, 12.).sin()).clamp(0.05, 0.95)
        }),
        ("square LFO", |n| {
            let at = n.rem_euclid(4_000.);
            let x = ((at % 2_000.) / SLEW as f64).min(1.);
            let x = 0.9 * x * x * (3. - 2. * x);
            if at < 2_000. { 0.05 + x } else { 0.95 - x }
        }),
        ("lane", |n| {
            0.05 + 0.9 * ((n / 192.).rem_euclid(2.) - 1.).abs()
        }),
    ]
}

fn render(hz: f64, width: impl Fn(f64) -> f64) -> (f64, Vec<f32>) {
    let mut osc = Osc::new(&mut Noise(123), 0.);
    let start = f64::from(osc.phase);
    let audio = (0..SPAN)
        .map(|n| {
            let width = width(n as f64) as f32;
            osc.chosen(OscWave::Pulse, hz as f32, 0., 1., width, 0.)
        })
        .collect();
    (start, audio)
}

#[test]
fn a_moving_pulse_edge_is_smoothed_by_its_own_speed() {
    // The higher the tone, the more the smoothing itself takes from it. With
    // the carrier's speed on that edge the lane at 55 Hz is at -36.
    for (hz, limit) in [(55., -45.), (440., -36.), (1760., -31.)] {
        for (what, width) in movements() {
            let (start, moving) = render(hz, width);
            let x = error(&moving, &drawn(hz, start, width));
            assert!(x < limit, "{hz} Hz, {what}: {x:.1} dB");
        }
    }
}
