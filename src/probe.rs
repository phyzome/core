//! Measurements on decoded, 48 kHz stereo frames (mono is duplicated).

use serde_json::{Value, json};

const RATE: usize = 48_000;
const SILENCE: f32 = 0.001; // -60 dBFS sample peak
const HOP: usize = RATE / 200; // 5 ms

fn seconds(frames: usize) -> f64 {
    frames as f64 / RATE as f64
}

fn integrated(samples: &[[f32; 2]], channels: u16) -> Option<f64> {
    // BS.1770 sums channel powers; don't count a mono source twice.
    crate::loudness::measure(samples.iter().map(|&[left, right]| {
        let right = if channels == 1 { 0.0 } else { f64::from(right) };
        [f64::from(left), right]
    }))
    .integrated_lufs
}

fn power(samples: &[[f32; 2]]) -> f64 {
    // Channel mean, not a mono downmix: opposite polarities never cancel.
    samples
        .iter()
        .map(|&[l, r]| f64::from(l).powi(2) + f64::from(r).powi(2))
        .sum::<f64>()
        / (2.0 * samples.len() as f64)
}

fn onsets(samples: &[[f32; 2]]) -> Vec<f64> {
    let mut times = Vec::new();
    let mut history = [0.0_f64; 10];
    let mut ready = 0;
    for (i, block) in samples.chunks(HOP).enumerate() {
        let energy = power(block);
        let previous = history.iter().copied().fold(0.0, f64::max);
        // Above -50 dBFS RMS and four times the strongest power in the
        // preceding 50 ms. Suppress repeat triggers for 50 ms after a hit.
        if i >= ready && energy > 1e-5 && energy > 4.0 * previous {
            times.push(seconds(i * HOP));
            ready = i + history.len();
        }
        history[i % history.len()] = energy;
    }
    times
}

pub(crate) fn analyze(samples: &[[f32; 2]], channels: u16) -> Value {
    let active = |frame: &[f32; 2]| frame[0].abs().max(frame[1].abs()) > SILENCE;
    let leading = samples.iter().position(active).unwrap_or(samples.len());
    let trailing = samples
        .iter()
        .rev()
        .position(active)
        .unwrap_or(samples.len());

    // Independent one-second readings, including the final partial window.
    // RMS remains available even below the meter's 400 ms minimum.
    let windows: Vec<_> = samples
        .chunks(RATE)
        .enumerate()
        .map(|(i, window)| {
            let energy = power(window);
            json!({
                "start_seconds": seconds(i * RATE),
                "end_seconds": seconds(i * RATE + window.len()),
                "integrated_lufs": integrated(window, channels),
                "rms_dbfs": (energy > 0.0).then(|| 10.0 * energy.log10()),
            })
        })
        .collect();
    json!({
        "integrated_lufs": integrated(samples, channels),
        "leading_silence_seconds": seconds(leading),
        "trailing_silence_seconds": seconds(trailing),
        "loudness_windows": windows,
        "onsets_seconds": onsets(samples),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn silent_and_empty() {
        let report = analyze(&vec![[0.0; 2]; RATE], 2);
        assert_eq!(report["leading_silence_seconds"], 1.0);
        assert_eq!(report["trailing_silence_seconds"], 1.0);
        assert_eq!(report["onsets_seconds"], json!([]));
        assert_eq!(report["integrated_lufs"], Value::Null);
        assert_eq!(report["loudness_windows"][0]["rms_dbfs"], Value::Null);
        assert_eq!(analyze(&[], 1)["loudness_windows"], json!([]));
    }

    #[test]
    fn short_opposite_polarity_bursts() {
        let mut samples = vec![[0.0; 2]; RATE / 4];
        for start in [2400, 7200] {
            samples[start..start + 1200].fill([0.5, -0.5]);
        }
        let report = analyze(&samples, 2);
        assert_eq!(report["leading_silence_seconds"], 0.05);
        assert_eq!(report["trailing_silence_seconds"], 0.075);
        assert_eq!(report["onsets_seconds"], json!([0.05, 0.15]));
        let window = &report["loudness_windows"][0];
        assert_eq!(window["end_seconds"], 0.25);
        assert_eq!(window["integrated_lufs"], Value::Null);
        assert!((window["rms_dbfs"].as_f64().unwrap() + 13.0103).abs() < 0.001);
    }

    #[test]
    fn mono_is_not_double_counted() {
        let samples: Vec<_> = (0..RATE * 5 / 4)
            .map(|i| [(0.5 * (TAU * 1000.0 * seconds(i)).sin()) as f32; 2])
            .collect();
        let mono = analyze(&samples, 1);
        let stereo = analyze(&samples, 2);
        let level = mono["integrated_lufs"].as_f64().unwrap();
        assert!((level + 9.03).abs() < 0.1);
        assert!((stereo["integrated_lufs"].as_f64().unwrap() - level - 3.0103).abs() < 0.001);
        let windows = &mono["loudness_windows"];
        assert!((windows[0]["integrated_lufs"].as_f64().unwrap() - level).abs() < 0.01);
        assert_eq!(windows[1]["start_seconds"], 1.0);
        assert_eq!(windows[1]["end_seconds"], 1.25);
        assert_eq!(windows[1]["integrated_lufs"], Value::Null);
        assert_eq!(mono["onsets_seconds"], json!([0.0]));
    }
}
