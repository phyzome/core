//! Linked, offline audio-layer dynamics. All time constants assume 48 kHz.
use super::Stereo;
use std::f64::consts::PI;

pub(super) fn process(audio: &mut [Stereo], de_ess_db: Option<f64>, ceiling_dbtp: Option<f64>) {
    if let Some(db) = de_ess_db {
        de_ess(audio, db);
    }
    if let Some(db) = ceiling_dbtp {
        limit(audio, 10_f64.powf(db / 20.));
    }
}

const MS: usize = 48;

fn sinc(x: f64) -> f64 {
    if x == 0. {
        1.
    } else {
        (PI * x).sin() / (PI * x)
    }
}

fn de_ess(audio: &mut [Stereo], threshold: f64) {
    // Causal 6–10 kHz Hann-windowed bandpass, 1 ms detector delay.
    // Keep the dry input history separate from the in-place gain reduction.
    const N: usize = 2 * MS + 1;
    let taps: [f64; N] = std::array::from_fn(|i| {
        let x = i as f64 - MS as f64;
        let lowpass = |khz| khz / 24. * sinc(x * khz / 24.);
        (lowpass(10.) - lowpass(6.)) * (0.5 + 0.5 * (PI * x / MS as f64).cos())
    });
    let mut history = [[0.; 2]; 2 * N];
    let mut squares = [[0.; 2]; MS];
    let mut power = [0_f64; 2];
    let mut reduction = 0.;
    let attack = 1. - (-1_f64 / 96.).exp();
    let release = 1. - (-1_f64 / 2400.).exp();
    for (i, frame) in audio.iter_mut().enumerate() {
        let pos = i % N;
        history[pos] = *frame;
        history[pos + N] = *frame;
        let mut band = [0.; 2];
        for (pair, tap) in history[pos + 1..].iter().zip(taps.iter()) {
            band[0] += pair[0] as f64 * tap;
            band[1] += pair[1] as f64 * tap;
        }
        for ch in 0..2 {
            let old = &mut squares[i % MS][ch];
            let new = band[ch] * band[ch];
            power[ch] += new - *old;
            *old = new;
        }
        let rms_db = 10. * (power[0].max(power[1]).max(1e-20) / MS as f64).log10();
        let target = (rms_db - threshold).max(0.) * 0.5;
        reduction += (target - reduction) * if target > reduction { attack } else { release };
        let gain = 10_f64.powf(-reduction / 20.) as f32;
        for x in frame {
            *x *= gain;
        }
    }
}

// Include original samples and 15 fractional phases. Zero-extension at
// both ends also measures ringing just outside the printed interval.
const R: usize = 48;
type Bank = [[f64; 2 * R]; 15];

fn bank() -> Bank {
    std::array::from_fn(|phase| {
        std::array::from_fn(|i| {
            let x = i as f64 + 1. - R as f64 - (phase + 1) as f64 / 16.;
            let a = PI * x / R as f64;
            sinc(x) * (0.42 + 0.5 * a.cos() + 0.08 * (2. * a).cos())
        })
    })
}

fn peaks(audio: &[Stereo], filters: &Bank, blocks: &mut [f64]) {
    blocks.fill(0.);
    for end in 0..audio.len() + 2 * R - 1 {
        let start = (end + 1).saturating_sub(2 * R);
        let input = &audio[start..(end + 1).min(audio.len())];
        let offset = (2 * R).saturating_sub(end + 1);
        let n = end.saturating_sub(R).min(audio.len() - 1);
        let top = &mut blocks[n / MS];
        *top = top.max(audio[n][0].abs().max(audio[n][1].abs()) as f64);
        if input.iter().all(|pair| *pair == [0.; 2]) {
            continue;
        }
        for taps in filters {
            let mut l = 0.;
            let mut r = 0.;
            for (pair, tap) in input.iter().zip(&taps[offset..]) {
                l += pair[0] as f64 * tap;
                r += pair[1] as f64 * tap;
            }
            *top = top.max(l.abs()).max(r.abs());
        }
    }
}

fn limit(audio: &mut [Stereo], ceiling: f64) {
    if audio.is_empty() {
        return;
    }
    let filters = bank();
    let mut blocks = vec![0.; audio.len().div_ceil(MS)];
    peaks(audio, &filters, &mut blocks);
    if blocks.iter().all(|&peak| peak <= ceiling) {
        return;
    }
    // Small reconstruction/rounding margin. Anticipate each hot block
    // over 5 ms; reach its gain before its first sample and hold through it.
    let target = ceiling * 0.995;
    let mut gain = 1_f64;
    let recovery = 1. - (-1_f64 / 50.).exp();
    for (i, chunk) in audio.chunks_mut(MS).enumerate() {
        let mut next = gain + (1. - gain) * recovery;
        for (j, &peak) in blocks[i..].iter().take(6).enumerate() {
            let required = (target / peak).min(1.);
            next = next.min(gain + (required - gain) / j.max(1) as f64);
            if j == 0 {
                gain = gain.min(required);
            }
        }
        for (k, frame) in chunk.iter_mut().enumerate() {
            let g = (gain + (next - gain) * k as f64 / MS as f64) as f32;
            frame[0] *= g;
            frame[1] *= g;
        }
        gain = next;
    }
    // Gain modulation can move intersample extrema. One final linked
    // constant correction preserves the envelope without iteration.
    peaks(audio, &filters, &mut blocks);
    let peak = blocks.into_iter().fold(0., f64::max);
    if peak > target {
        for x in audio.iter_mut().flatten() {
            *x *= (target / peak) as f32;
        }
    }
}

#[cfg(test)]
mod tests;
