use super::process;
use std::f64::consts::{FRAC_PI_4, PI, TAU};

type Frame = [f32; 2];
const MS: usize = 48;
const THRESHOLD: f64 = -15.03;
const CEILING: f64 = -1.0;

fn db(amplitude: f64) -> f64 {
    20.0 * amplitude.log10()
}

fn check(label: &str, measured: f64, expected: f64, tolerance: f64) {
    println!("{label}: {measured:.6} dB (expected {expected:.6} ± {tolerance})");
    assert!((measured - expected).abs() <= tolerance, "{label}");
}

fn sine(n: usize, hz: f64) -> f64 {
    (TAU * hz * n as f64 / 48_000.0).sin()
}

fn burst(hz: f64, amplitude: f64, phase: f64, duration_ms: usize, ramp_ms: usize) -> Vec<Frame> {
    let len = duration_ms * MS;
    (0..len)
        .map(|n| {
            let edge = n.min(len - 1 - n).min(ramp_ms * MS);
            let ramp = 0.5 - 0.5 * (PI * edge as f64 / (ramp_ms * MS) as f64).cos();
            let wave = (TAU * hz * n as f64 / 48_000.0 + phase).sin();
            [(amplitude * wave * ramp) as f32; 2]
        })
        .collect()
}

fn intersample_tone() -> Vec<Frame> {
    burst(12_000.0, 1.2, FRAC_PI_4, 400, 10)
}

fn center(audio: &[Frame]) -> &[Frame] {
    let mid = audio.len() / 2;
    &audio[mid - 50 * MS..mid + 50 * MS]
}

fn rms_db(audio: &[Frame]) -> f64 {
    let power: f64 = audio.iter().map(|f| f64::from(f[0]).powi(2)).sum();
    db((power / audio.len() as f64).sqrt())
}

fn sample_peak(audio: &[Frame]) -> f64 {
    audio.iter().flatten().fold(0.0, |peak, &x| {
        assert!(x.is_finite());
        peak.max(f64::from(x).abs())
    })
}

// Independent 32x reconstruction: integer samples plus 31 fractional phases
// of a Blackman-windowed sinc. Include the full ring-out on both sides.
fn true_peak(audio: &[Frame]) -> f64 {
    const TAPS: usize = 64;
    let mut peak = sample_peak(audio);
    let mut padded = vec![[0.0; 2]; TAPS - 1];
    padded.extend_from_slice(audio);
    padded.resize(padded.len() + TAPS - 1, [0.0; 2]);
    for phase in 1..32 {
        let mut weights = [0.0; TAPS];
        for (i, w) in weights.iter_mut().enumerate() {
            let x = PI * (i as f64 - 31.0 - phase as f64 / 32.0);
            let window = 0.42 + 0.5 * (x / 32.0).cos() + 0.08 * (x / 16.0).cos();
            *w = window * x.sin() / x;
        }
        let dc: f64 = weights.iter().sum();
        for frames in padded.windows(TAPS) {
            let mut left = 0.0;
            let mut right = 0.0;
            for (frame, &w) in frames.iter().zip(&weights) {
                left += f64::from(frame[0]) * w;
                right += f64::from(frame[1]) * w;
            }
            peak = peak.max(left.abs().max(right.abs()) / dc);
        }
    }
    peak
}

#[test]
fn sibilance_and_out_of_band_control() {
    let input = db(0.5 / 2.0_f64.sqrt());
    let reduction = (input - THRESHOLD) * (1.0 - 1.0 / 2.0);
    for (hz, expected) in [(8_000.0, reduction), (1_000.0, 0.0)] {
        let mut audio = burst(hz, 0.5, 0.0, 200, 5);
        let before = rms_db(center(&audio));
        process(&mut audio, Some(THRESHOLD), None);
        let after = rms_db(center(&audio));
        println!("{hz} Hz");
        check("input RMS", before, input, 0.001);
        check("output RMS", after, input - expected, 0.2);
        check("reduction", before - after, expected, 0.2);
    }
}

// Coherent quadrature projection over whole cycles rejects the 8 kHz burst.
fn pilot_db(audio: &[Frame]) -> f64 {
    let mut sin = 0.0;
    let mut cos = 0.0;
    for (n, frame) in audio.iter().enumerate() {
        let phase = TAU * n as f64 / MS as f64;
        sin += f64::from(frame[0]) * phase.sin();
        cos += f64::from(frame[0]) * phase.cos();
    }
    db(2.0_f64.sqrt() * sin.hypot(cos) / audio.len() as f64)
}

#[test]
fn wideband_ducking_and_release() {
    let mut audio: Vec<_> = (0..800 * MS)
        .map(|n| [(0.1 * sine(n, 1_000.0)) as f32; 2])
        .collect();
    let high_band = burst(8_000.0, 0.5, 0.0, 200, 5);
    for (frame, high) in audio[300 * MS..].iter_mut().zip(high_band) {
        *frame = [frame[0] + high[0]; 2];
    }
    process(&mut audio, Some(THRESHOLD), None);
    let baseline = db(0.1 / 2.0_f64.sqrt());
    let reduction = (db(0.5 / 2.0_f64.sqrt()) - THRESHOLD) / 2.0;
    let before = pilot_db(&audio[100 * MS..200 * MS]);
    let during = pilot_db(center(&audio));
    let after = pilot_db(&audio[700 * MS..]);
    check("pilot before", before, baseline, 0.2);
    check("pilot during", during, baseline - reduction, 0.2);
    check("pilot 250 ms after", after, before, 0.2);
}

#[test]
fn limiter_catches_intersample_peaks() {
    let mut audio = intersample_tone();
    let before = rms_db(center(&audio));
    let expected_sample = db(1.2 * FRAC_PI_4.sin());
    check(
        "input sample peak",
        db(sample_peak(&audio)),
        expected_sample,
        0.001,
    );
    check("input dBTP", db(true_peak(&audio)), db(1.2), 0.01);
    process(&mut audio, None, Some(CEILING));
    let reduction = before - rms_db(center(&audio));
    check("steady reduction", reduction, db(1.2) - CEILING, 0.1);
    check("output dBTP", db(true_peak(&audio)), CEILING, 0.1);
}

#[test]
fn de_essing_precedes_limiting() {
    // The fast onset needs limiting, but once the detector settles the
    // reduction should reflect the original 1.2 peak, not a limited input.
    let mut audio = burst(8_000.0, 1.2, 0.0, 400, 1);
    let input = rms_db(center(&audio));
    let mut reversed = audio.clone();
    process(&mut reversed, None, Some(CEILING));
    process(&mut reversed, Some(THRESHOLD), None);
    process(&mut audio, Some(THRESHOLD), Some(CEILING));
    let peak = db(true_peak(&audio));
    check("combined onset dBTP", peak, CEILING, 0.1);
    assert!(peak <= CEILING);
    let settled = rms_db(&audio[300 * MS..390 * MS]);
    check("combined RMS", settled, (input + THRESHOLD) / 2.0, 0.1);
    assert!(settled - rms_db(&reversed[300 * MS..390 * MS]) > 1.);
}

#[test]
fn limiter_between_grid_points() {
    // At 12 kHz the extrema fall halfway between adjacent 16x phases.
    for hz in [12_000., 19_200.] {
        let mut audio = burst(hz, 1.15, FRAC_PI_4 + PI / 64., 80, 5);
        check("off-grid input dBTP", db(true_peak(&audio)), db(1.15), 0.02);
        process(&mut audio, None, Some(CEILING));
        let peak = db(true_peak(&audio));
        check("off-grid output dBTP", peak, CEILING, 0.1);
        assert!(peak <= CEILING);
    }
}

#[test]
#[ignore = "timed full-length two-scan limiter workload; use optimized test profile"]
fn dense_layer_cost() {
    let seconds = crate::model::MAX_SCORE_SECONDS as usize + super::super::INSTRUMENT_TAIL_SECONDS;
    let mut audio = burst(12_000., 1.2, FRAC_PI_4, seconds * 1000, 1);
    let start = std::time::Instant::now();
    process(&mut audio, None, Some(CEILING));
    let elapsed = start.elapsed();
    println!("{seconds}s dense stereo limiter: {elapsed:?}");
    check(
        "dense sample peak",
        db(sample_peak(&audio)),
        CEILING + db(FRAC_PI_4.sin()),
        0.1,
    );
    assert!(elapsed.as_secs_f64() < seconds as f64);
}

#[test]
fn bypass_is_bit_exact_without_delay() {
    for input in [burst(8_000.0, 0.5, 0.0, 200, 5), intersample_tone()] {
        let mut output = input.clone();
        process(&mut output, None, None);
        let residual = input
            .iter()
            .flatten()
            .zip(output.iter().flatten())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0_f32, f32::max);
        println!("bypass maximum residual: {residual}");
        let samples = db(sample_peak(&input));
        let reconstructed = db(true_peak(&input));
        check("bypass sample peak", db(sample_peak(&output)), samples, 0.0);
        check("bypass dBTP", db(true_peak(&output)), reconstructed, 0.0);
        for (x, y) in input.iter().zip(output) {
            assert_eq!(x.map(f32::to_bits), y.map(f32::to_bits));
        }
    }
}

#[test]
fn sample_clipping_negative_control_misses_overshoot() {
    let mut audio = intersample_tone();
    let limit = 10.0_f64.powf(CEILING / 20.0) as f32;
    let mut clipped = 0;
    for x in audio.iter_mut().flatten() {
        let limited = x.clamp(-limit, limit);
        clipped += usize::from(*x != limited);
        *x = limited;
    }
    let peak = db(true_peak(&audio));
    println!("sample-only clipped samples: {clipped}, reconstructed {peak:.6} dBTP");
    assert_eq!(clipped, 0);
    check("missed overshoot", peak - CEILING, db(1.2) - CEILING, 0.01);
}

#[test]
fn de_esser_links_quiet_channel_to_sibilant_channel() {
    let mut audio = burst(8_000.0, 0.5, 0.0, 200, 5);
    for frame in &mut audio {
        frame[0] = -0.125 * frame[1];
    }
    let before = rms_db(center(&audio));
    process(&mut audio, Some(THRESHOLD), None);
    let reduction = before - rms_db(center(&audio));
    println!("linked quiet channel reduction: {reduction:.6} dB");
    assert!(reduction > 1.0);
    for [left, right] in audio {
        assert!((left + 0.125 * right).abs() < 1e-6);
    }
}

#[test]
fn limiter_links_transients_at_edges_and_recovers_between_them() {
    let mut audio = vec![[0.025, -0.1]; 600 * MS];
    let last = audio.len() - 1;
    for n in [0, 1, 100 * MS, last - 1, last] {
        audio[n] = [0.4, -1.6];
    }
    process(&mut audio, None, Some(CEILING));
    let peak = db(true_peak(&audio));
    println!("linked transient peak: {peak:.6} dBTP");
    assert!(peak <= CEILING + 0.1);
    for n in [0, 1, 100 * MS, last - 1, last] {
        assert!(audio[n][1] < -0.4);
    }
    for &[left, right] in &audio {
        assert!((left + 0.25 * right).abs() < 1e-6);
    }
    let recovered = rms_db(&audio[450 * MS..550 * MS]);
    check("limiter recovered quiet channel", recovered, db(0.025), 0.2);
}

#[test]
fn silence_stays_silent() {
    for len in [0, 1, 300 * MS] {
        let mut audio = vec![[0.0; 2]; len];
        process(&mut audio, Some(THRESHOLD), Some(CEILING));
        let peak = sample_peak(&audio);
        println!("{len} silent frames: peak {peak}");
        assert_eq!(peak, 0.0);
    }
}
