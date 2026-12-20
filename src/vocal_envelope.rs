//! Standalone formant-envelope correction for aligned 48 kHz stereo vocal stems.
//!
//! `original` is the pre-shift stem, `shifted` its pitch-shifted counterpart, and
//! `pitch_ratio(center)` gives `f0_shifted / f0_original` for the STFT window
//! centred on sample `center` (clamped to the common prefix). A fixed-size
//! 2048-sample STFT (75% overlap, square-root periodic Hann analysis/synthesis)
//! measures overlapping power bands up to 8 kHz, smoothed across the
//! wider estimated harmonic spacing before division. The same
//! stereo-linked, bounded amplitude gain (0.125 to 8) is applied to both channels
//! of each `shifted` window, pulling its smooth envelope toward `original`
//! without replacing fine harmonic structure. A mean-removed, 8x-decimated
//! autocorrelation voicing guard (lags 5 to 150, 40-1200 Hz; with a white-noise
//! correlation-floor discount) gates the gains; windows with zero guard are
//! reconstructed unchanged. Fixed `Scratch` storage is length-independent and
//! the function allocates nothing.
//!
//! Bypass/parameters: non-finite `strength` or `strength <= 0` copies the common
//! prefix of `shifted` transparently. `strength` above 1 saturates to 1. A window
//! whose ratio is non-finite, non-positive, or unity (within 1e-6) is
//! reconstructed unchanged. Otherwise the ratio relates the two spacing
//! estimates; gains come from the aligned envelopes, not pitch resynthesis.
//! Whole-clip unity bypass is the caller's responsibility. Input samples that
//! are non-finite are treated as zero.
//!
//! Length mismatch: let `n = min(original.len(), shifted.len(), output.len())`.
//! Only that common prefix is processed; extra input is ignored and every extra
//! `output` slot is zeroed. Bypass copies the common prefix of `shifted`.
//! Outputs are always finite: non-finite and subnormal values become zero.

use std::f32::consts::TAU;

const SAMPLE_RATE: f32 = 48_000.0;
const N: usize = 2048;
const HOP: usize = N / 4;
const BINS: usize = N / 2 + 1;
const DECIM: usize = 8;
const DECIM_LEN: usize = N / DECIM;
const MIN_LAG: usize = 5;
const MAX_LAG: usize = 150;
const NOISE_GUARD: f64 = 3.0;
const BANDS: usize = 33;
const UNITY_BAND: usize = BANDS;
const CORRECTION_MAX_HZ: f32 = 8_000.0;
// Narrow low bands keep nearby vowel peaks separate. Widen above
// 1.6 kHz as the resonance bandwidths grow.
const BAND_CENTERS_HZ: [f32; BANDS] = [
    120.0, 220.0, 320.0, 400.0, 480.0, 560.0, 640.0, 720.0, 800.0, 880.0, 960.0, 1040.0, 1120.0,
    1200.0, 1280.0, 1360.0, 1440.0, 1520.0, 1600.0, 1720.0, 1880.0, 2120.0, 2380.0, 2660.0, 2970.0,
    3320.0, 3720.0, 4180.0, 4700.0, 5280.0, 5920.0, 6620.0, 7600.0,
];
const MIN_GAIN: f32 = 0.125;
const MAX_GAIN: f32 = 8.0;
const ENV_EPS: f32 = 1e-20;
const VOICING_LOW: f32 = 0.35;
const VOICING_HIGH: f32 = 0.65;
const BYPASS_EPS: f32 = 1e-6;

#[derive(Clone, Copy, Default)]
struct C {
    re: f32,
    im: f32,
}

struct Scratch {
    work: [C; N],
    spec_l: [C; N],
    spec_r: [C; N],
    window: [f32; N],
    dec_l: [f32; DECIM_LEN],
    dec_r: [f32; DECIM_LEN],
    orig_pow: [f32; BANDS],
    shift_pow: [f32; BANDS],
    gains: [f32; BANDS + 1],
    bin_lo: [u8; BINS],
    bin_hi: [u8; BINS],
    bin_mix: [f32; BINS],
}

pub(crate) fn correct_vocal_envelope(
    original: &[[f32; 2]],
    shifted: &[[f32; 2]],
    pitch_ratio: impl Fn(usize) -> f32,
    strength: f32,
    output: &mut [[f32; 2]],
) {
    let n = original.len().min(shifted.len()).min(output.len());
    output[n..].fill([0.0; 2]);
    if n == 0 {
        return;
    }

    if !strength.is_finite() || strength <= 0.0 {
        for i in 0..n {
            output[i] = shifted[i].map(clean);
        }
        return;
    }
    let strength = strength.min(1.0);

    let mut s = Scratch {
        work: [C::default(); N],
        spec_l: [C::default(); N],
        spec_r: [C::default(); N],
        window: [0.0; N],
        dec_l: [0.0; DECIM_LEN],
        dec_r: [0.0; DECIM_LEN],
        orig_pow: [0.0; BANDS],
        shift_pow: [0.0; BANDS],
        gains: [1.0; BANDS + 1],
        bin_lo: [0; BINS],
        bin_hi: [0; BINS],
        bin_mix: [0.0; BINS],
    };
    init_scratch(&mut s);
    output[..n].fill([0.0; 2]);
    let last = (n - 1) / HOP;
    let max_center = n as isize - 1;
    for k in 0..=(last + 3) {
        let start = (k as isize - 3) * HOP as isize;
        let center = (start + (N / 2) as isize).clamp(0, max_center) as usize;
        let ratio = pitch_ratio(center);
        if !ratio.is_finite() || ratio <= 0.0 || (ratio - 1.0).abs() <= BYPASS_EPS {
            overlap_add_unmodified(shifted, start, n, &s.window, output);
            continue;
        }
        decimate_frame(original, start, n, &mut s.dec_l, &mut s.dec_r);
        let (r_orig, orig_hz) = periodicity(&s.dec_l, &s.dec_r);
        decimate_frame(shifted, start, n, &mut s.dec_l, &mut s.dec_r);
        let (r_shift, shift_hz) = periodicity(&s.dec_l, &s.dec_r);
        let guard = voicing(r_orig) * voicing(r_shift);
        if guard <= 0.0 {
            overlap_add_unmodified(shifted, start, n, &s.window, output);
            continue;
        }

        s.orig_pow.fill(0.0);
        for ch in 0..2 {
            load_frame(original, start, n, ch, &s.window, &mut s.work);
            fft(&mut s.work, false);
            accumulate_bands(&s.work, &mut s.orig_pow, &s.bin_lo, &s.bin_hi, &s.bin_mix);
        }
        load_frame(shifted, start, n, 0, &s.window, &mut s.spec_l);
        fft(&mut s.spec_l, false);
        load_frame(shifted, start, n, 1, &s.window, &mut s.spec_r);
        fft(&mut s.spec_r, false);
        s.shift_pow.fill(0.0);
        accumulate_bands(
            &s.spec_l,
            &mut s.shift_pow,
            &s.bin_lo,
            &s.bin_hi,
            &s.bin_mix,
        );
        accumulate_bands(
            &s.spec_r,
            &mut s.shift_pow,
            &s.bin_lo,
            &s.bin_hi,
            &s.bin_mix,
        );
        let spacing = if ratio > 1. {
            shift_hz.max(orig_hz * ratio)
        } else {
            orig_hz.max(shift_hz / ratio)
        };
        compute_gains(&mut s, strength, guard, spacing.min(1200.));
        apply_gains(&mut s);
        fft(&mut s.spec_l, true);
        fft(&mut s.spec_r, true);
        overlap_add_processed(start, n, &s.window, &s.spec_l, &s.spec_r, output);
    }

    for frame in &mut output[..n] {
        frame[0] = clean(frame[0] * 0.5);
        frame[1] = clean(frame[1] * 0.5);
    }
}

fn init_scratch(s: &mut Scratch) {
    // Signal path: the indexed loop is kept as written so the arithmetic is unchanged.
    #[allow(clippy::needless_range_loop)]
    for i in 0..N {
        s.window[i] = (0.5 - 0.5 * (TAU * i as f32 / N as f32).cos()).sqrt();
    }
    let last = BANDS - 1;
    for k in 0..BINS {
        let f = k as f32 * SAMPLE_RATE / N as f32;
        let (lo, hi, mix) = if f <= BAND_CENTERS_HZ[0] {
            (0, 0, 0.0)
        } else if f >= CORRECTION_MAX_HZ {
            (UNITY_BAND, UNITY_BAND, 0.0)
        } else if f >= BAND_CENTERS_HZ[last] {
            (
                last,
                UNITY_BAND,
                (f - BAND_CENTERS_HZ[last]) / (CORRECTION_MAX_HZ - BAND_CENTERS_HZ[last]),
            )
        } else {
            let mut j = 0;
            while j + 1 < BANDS && f >= BAND_CENTERS_HZ[j + 1] {
                j += 1;
            }
            let t = (f - BAND_CENTERS_HZ[j]) / (BAND_CENTERS_HZ[j + 1] - BAND_CENTERS_HZ[j]);
            (j, j + 1, t)
        };
        s.bin_lo[k] = lo as u8;
        s.bin_hi[k] = hi as u8;
        s.bin_mix[k] = mix;
    }
    s.gains[UNITY_BAND] = 1.0;
}

fn fft(a: &mut [C; N], inverse: bool) {
    let mut j = 0usize;
    for i in 1..N {
        let mut bit = N >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= N {
        let angle = (if inverse { TAU } else { -TAU }) / len as f32;
        let (sin, cos) = angle.sin_cos();
        let step = C { re: cos, im: sin };
        let half = len >> 1;
        let mut start = 0;
        while start < N {
            let mut w = C { re: 1.0, im: 0.0 };
            for k in 0..half {
                let u = a[start + k];
                let v = cmul(a[start + k + half], w);
                a[start + k] = C {
                    re: u.re + v.re,
                    im: u.im + v.im,
                };
                a[start + k + half] = C {
                    re: u.re - v.re,
                    im: u.im - v.im,
                };
                w = cmul(w, step);
            }
            start += len;
        }
        len <<= 1;
    }
    if inverse {
        let scale = 1.0 / N as f32;
        for x in a.iter_mut() {
            x.re *= scale;
            x.im *= scale;
        }
    }
}

fn cmul(a: C, b: C) -> C {
    C {
        re: a.re * b.re - a.im * b.im,
        im: a.re * b.im + a.im * b.re,
    }
}

fn add_power(
    p: f32,
    k: usize,
    bands: &mut [f32; BANDS],
    lo: &[u8; BINS],
    hi: &[u8; BINS],
    mix: &[f32; BINS],
) {
    let a = lo[k] as usize;
    let b = hi[k] as usize;
    let t = mix[k];
    if a < BANDS {
        bands[a] += p * (1.0 - t);
    }
    if b < BANDS {
        bands[b] += p * t;
    }
}

fn accumulate_bands(
    spec: &[C; N],
    bands: &mut [f32; BANDS],
    lo: &[u8; BINS],
    hi: &[u8; BINS],
    mix: &[f32; BINS],
) {
    // Signal path: the indexed loop is kept as written so the arithmetic is unchanged.
    #[allow(clippy::needless_range_loop)]
    for k in 1..BINS {
        let c = spec[k];
        add_power(c.re * c.re + c.im * c.im, k, bands, lo, hi, mix);
    }
}

fn compute_gains(s: &mut Scratch, strength: f32, guard: f32, spacing: f32) {
    // A triangular kernel with its first null at one harmonic spacing
    // averages the comb, not its log (which would overweight empty bands).
    // Both sums use identical weights so their normalization cancels.
    let first = BAND_CENTERS_HZ.partition_point(|&hz| hz < spacing + SAMPLE_RATE / N as f32);
    // As the harmonic grid gets coarse, avoid large corrections
    // inferred from just one partial per resonance.
    let amount = strength * guard * (300. / spacing).min(1.).powi(2);
    for (b, &center) in BAND_CENTERS_HZ.iter().enumerate().skip(first) {
        let (mut original, mut shifted) = (ENV_EPS, ENV_EPS);
        for (i, &hz) in BAND_CENTERS_HZ.iter().enumerate() {
            let weight = 1.0 - (hz - center).abs() / spacing;
            if weight > 0.0 {
                original += weight * s.orig_pow[i];
                shifted += weight * s.shift_pow[i];
            }
        }
        let ratio = original / shifted;
        let base = if ratio.is_nan() {
            1.0
        } else {
            ratio.sqrt().clamp(MIN_GAIN, MAX_GAIN)
        };
        let g = if b == first {
            base.clamp(0.55, 1.8)
        } else {
            base
        };
        let g = g.powf(amount);
        s.gains[b] = if g.is_finite() {
            g.clamp(MIN_GAIN, MAX_GAIN)
        } else {
            1.0
        };
    }
    // Below the first common support, neither leakage nor rumble is a
    // reliable estimate. Hold a limited gain across both fundamentals.
    let low = s.gains[first];
    s.gains[..first].fill(low);
    s.gains[UNITY_BAND] = 1.0;
}

fn scale_bin(c: &mut C, gain: f32) {
    c.re *= gain;
    c.im *= gain;
}

fn apply_gains(s: &mut Scratch) {
    for k in 0..BINS {
        let gain = if k == 0 || k == N / 2 {
            1.0
        } else {
            let a = s.bin_lo[k] as usize;
            let b = s.bin_hi[k] as usize;
            let t = s.bin_mix[k];
            s.gains[a] + (s.gains[b] - s.gains[a]) * t
        };
        scale_bin(&mut s.spec_l[k], gain);
        scale_bin(&mut s.spec_r[k], gain);
        if k > 0 && k < N / 2 {
            scale_bin(&mut s.spec_l[N - k], gain);
            scale_bin(&mut s.spec_r[N - k], gain);
        }
    }
}

fn finite_in(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn clean(v: f32) -> f32 {
    if v.is_finite() && (v == 0.0 || v.abs() >= f32::MIN_POSITIVE) {
        v
    } else {
        0.0
    }
}

fn load_frame(
    src: &[[f32; 2]],
    start: isize,
    n: usize,
    ch: usize,
    window: &[f32; N],
    dst: &mut [C; N],
) {
    for i in 0..N {
        let idx = start + i as isize;
        let x = if idx >= 0 && (idx as usize) < n {
            finite_in(src[idx as usize][ch])
        } else {
            0.0
        };
        dst[i] = C {
            re: x * window[i],
            im: 0.0,
        };
    }
}

fn decimate_frame(
    src: &[[f32; 2]],
    start: isize,
    n: usize,
    l: &mut [f32; DECIM_LEN],
    r: &mut [f32; DECIM_LEN],
) {
    let inv = 1.0 / DECIM as f32;
    for d in 0..DECIM_LEN {
        let (mut sl, mut sr) = (0.0f32, 0.0f32);
        for j in 0..DECIM {
            let idx = start + (d * DECIM + j) as isize;
            if idx >= 0 && (idx as usize) < n {
                let frame = src[idx as usize];
                sl += finite_in(frame[0]);
                sr += finite_in(frame[1]);
            }
        }
        l[d] = sl * inv;
        r[d] = sr * inv;
    }
    let mean_l: f32 = l.iter().map(|&v| v / DECIM_LEN as f32).sum();
    let mean_r: f32 = r.iter().map(|&v| v / DECIM_LEN as f32).sum();
    for i in 0..DECIM_LEN {
        l[i] -= mean_l;
        r[i] -= mean_r;
    }
}

fn periodicity(x: &[f32; DECIM_LEN], y: &[f32; DECIM_LEN]) -> (f32, f32) {
    let mut best = 0.0f64;
    let mut scores = [0.0; MAX_LAG + 2];
    // Measure both neighbours even at the search boundaries. Otherwise
    // the falling zero-lag shoulder of a low note looks like a peak.
    for lag in MIN_LAG - 1..=MAX_LAG + 1 {
        let (mut num, mut e0, mut e1) = (0.0f64, 0.0f64, 0.0f64);
        for i in 0..(DECIM_LEN - lag) {
            let (a, b) = (x[i] as f64, y[i] as f64);
            let (c, d) = (x[i + lag] as f64, y[i + lag] as f64);
            num += a * c + b * d;
            e0 += a * a + b * b;
            e1 += c * c + d * d;
        }
        let den = (e0 * e1).sqrt();
        if den > 0.0 {
            let floor = NOISE_GUARD / (2.0 * (DECIM_LEN - lag) as f64).sqrt();
            let r = (num / den - floor) / (1.0 - floor);
            scores[lag] = r;
            if (MIN_LAG..=MAX_LAG).contains(&lag) && r > best {
                best = r;
            }
        }
    }
    // The global maximum often occurs several periods later when the
    // true period is fractional. Prefer the first comparable peak.
    let lag = (MIN_LAG..=MAX_LAG)
        .find(|&i| {
            scores[i] >= 0.8 * best && scores[i] >= scores[i - 1] && scores[i] >= scores[i + 1]
        })
        .unwrap_or(MIN_LAG);
    (
        best.clamp(0.0, 1.0) as f32,
        SAMPLE_RATE / (DECIM * lag) as f32,
    )
}

fn voicing(r: f32) -> f32 {
    let t = ((r - VOICING_LOW) / (VOICING_HIGH - VOICING_LOW)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn overlap_add_unmodified(
    src: &[[f32; 2]],
    start: isize,
    n: usize,
    window: &[f32; N],
    output: &mut [[f32; 2]],
) {
    // Signal path: the indexed loop is kept as written so the arithmetic is unchanged.
    #[allow(clippy::needless_range_loop)]
    for i in 0..N {
        let idx = start + i as isize;
        if idx >= 0 && (idx as usize) < n {
            let w2 = window[i] * window[i];
            let frame = src[idx as usize];
            let dst = &mut output[idx as usize];
            dst[0] += finite_in(frame[0]) * w2;
            dst[1] += finite_in(frame[1]) * w2;
        }
    }
}

fn overlap_add_processed(
    start: isize,
    n: usize,
    window: &[f32; N],
    left: &[C; N],
    right: &[C; N],
    output: &mut [[f32; 2]],
) {
    for i in 0..N {
        let idx = start + i as isize;
        if idx >= 0 && (idx as usize) < n {
            let w = window[i];
            let dst = &mut output[idx as usize];
            dst[0] += left[i].re * w;
            dst[1] += right[i].re * w;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const TEST_RATE: f32 = 48_000.0;
    const VOICED_LEN: usize = 12_000;
    const MEASURE_BANDS: [(f32, f32); 9] = [
        (80.0, 250.0),
        (250.0, 450.0),
        (450.0, 900.0),
        (900.0, 1300.0),
        (1300.0, 1900.0),
        (1900.0, 2700.0),
        (2700.0, 3600.0),
        (3600.0, 4500.0),
        (4500.0, 6000.0),
    ];

    fn formant_env(f: f32, centers: [f32; 3]) -> f32 {
        let bump = |c: f32, w: f32| (-0.5 * ((f - c) / w).powi(2)).exp();
        0.04 + bump(centers[0], 120.0)
            + 0.85 * bump(centers[1], 190.0)
            + 0.65 * bump(centers[2], 260.0)
    }

    fn synth_voiced(f0: f32, formant_scale: f32, centers: [f32; 3]) -> Vec<[f32; 2]> {
        let n = VOICED_LEN;
        let mut out = vec![[0.0f32; 2]; n];
        let (rs, rc) = 0.25f32.sin_cos();
        let mut k = 1usize;
        loop {
            let f = k as f32 * f0;
            if f > 8000.0 {
                break;
            }
            let amp = 0.04 * formant_env(f / formant_scale, centers);
            let step = TAU * f / TEST_RATE;
            let mut phase = (0.37 * k as f32) % TAU;
            for frame in &mut out {
                let (s, c) = phase.sin_cos();
                frame[0] += amp * s;
                frame[1] += 0.9 * amp * (s * rc + c * rs);
                phase += step;
                if phase > TAU {
                    phase -= TAU;
                }
            }
            k += 1;
        }
        out
    }

    fn harmonic_power(samples: &[[f32; 2]], f: f32) -> f64 {
        let omega = std::f64::consts::TAU * f64::from(f) / 48_000.0;
        let (sin, cos) = omega.sin_cos();
        let (mut c, mut s) = (1.0f64, 0.0f64);
        let (mut rl, mut il, mut rr, mut ir) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for (i, frame) in samples.iter().enumerate() {
            rl += f64::from(frame[0]) * c;
            il -= f64::from(frame[0]) * s;
            rr += f64::from(frame[1]) * c;
            ir -= f64::from(frame[1]) * s;
            let next_c = c * cos - s * sin;
            let next_s = c * sin + s * cos;
            c = next_c;
            s = next_s;
            if i % 512 == 511 {
                let inv = 1.0 / (c * c + s * s).sqrt();
                c *= inv;
                s *= inv;
            }
        }
        let norm = 2.0 / samples.len().max(1) as f64;
        norm * norm * (rl * rl + il * il + rr * rr + ir * ir)
    }

    fn harmonic_band_energy(samples: &[[f32; 2]], f0: f32, bands: &[(f32, f32)]) -> Vec<f32> {
        let mut e = vec![0.0f64; bands.len()];
        let mut k = 1usize;
        loop {
            let f = k as f32 * f0;
            if f >= bands[bands.len() - 1].1 {
                break;
            }
            let p = harmonic_power(samples, f);
            for (b, &(lo, hi)) in bands.iter().enumerate() {
                if f >= lo && f < hi {
                    e[b] += p;
                    break;
                }
            }
            k += 1;
        }
        e.into_iter().map(|v| v as f32).collect()
    }

    fn normalized(e: &[f32]) -> Vec<f32> {
        let sum: f32 = e.iter().sum();
        assert!(sum > 0.0);
        e.iter().map(|v| v / sum).collect()
    }

    fn l1(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum()
    }

    fn check_shift(
        original: &[[f32; 2]],
        shifted: &[[f32; 2]],
        orig_f0: f32,
        ratio: f32,
        shifted_f0: f32,
        min_fund: f64,
    ) {
        let target = normalized(&harmonic_band_energy(original, orig_f0, &MEASURE_BANDS));
        let mut output = vec![[0.0f32; 2]; VOICED_LEN];
        correct_vocal_envelope(original, shifted, |_| ratio, 1.0, &mut output);
        assert!(output.iter().flatten().all(|v| v.is_finite()));
        assert!(rms(&output) <= MAX_GAIN * rms(shifted));
        let mut repeat = shifted.to_vec();
        correct_vocal_envelope(original, shifted, |_| ratio, 1.0, &mut repeat);
        assert!(repeat == output);

        let before = normalized(&harmonic_band_energy(shifted, shifted_f0, &MEASURE_BANDS));
        let after = normalized(&harmonic_band_energy(&output, shifted_f0, &MEASURE_BANDS));
        let d_before = l1(&before, &target);
        let d_after = l1(&after, &target);
        assert!(
            d_after < 0.65 * d_before,
            "ratio {ratio}: formant-band L1 error {d_before:.3} -> {d_after:.3}"
        );

        let shifted_fund = harmonic_power(shifted, shifted_f0);
        let output_fund = harmonic_power(&output, shifted_f0);
        assert!(
            output_fund > min_fund * shifted_fund,
            "ratio {ratio}: shifted fundamental was not retained"
        );
        if ratio > 1.0 {
            let old_fund = harmonic_power(&output, orig_f0);
            assert!(
                old_fund < 0.05 * output_fund,
                "ratio {ratio}: output acquired the original {orig_f0} Hz fundamental"
            );
        } else {
            // The original pitch may be much stronger than the shifted one even
            // in the input. Odd harmonics distinguish the shifted series.
            let mut odd = 0.0;
            let mut total = 0.0;
            for h in 1..=60 {
                let p = harmonic_power(&output, shifted_f0 * h as f32);
                total += p;
                if h % 2 == 1 {
                    odd += p;
                }
            }
            assert!(
                odd > 0.25 * total,
                "ratio {ratio}: {shifted_f0} Hz subharmonic was replaced by {orig_f0} Hz-only pitch"
            );
        }
    }

    fn check_vowel(centers: [f32; 3]) {
        let original = synth_voiced(120.0, 1.0, centers);
        for &(ratio, shifted_f0) in &[(2.0f32, 240.0f32), (0.5f32, 60.0f32)] {
            let shifted = synth_voiced(shifted_f0, ratio, centers);
            check_shift(&original, &shifted, 120.0, ratio, shifted_f0, 0.05);
        }
    }

    #[test]
    fn sparse_harmonics_keep_the_shifted_period_and_vowel() {
        let centers = [600., 1500., 2500.];
        for hz in [160., 220., 330., 400., 440.] {
            let original = synth_voiced(hz, 1., centers);
            for ratio in [0.5, 2_f32.powf(-7. / 12.), 2.] {
                let f0 = hz * ratio;
                let shifted = synth_voiced(f0, ratio, centers);
                // Compare with the known vowel sampled on the NEW harmonic
                // grid, not energy in bins that the shifted note cannot hit.
                let harmonics = (6000. / f0) as usize;
                let target: Vec<_> = (1..=harmonics)
                    .map(|k| formant_env(f0 * k as f32, centers).powi(2))
                    .collect();
                let target = normalized(&target);
                let powers = |pcm: &[[f32; 2]]| -> Vec<f32> {
                    (1..=harmonics)
                        .map(|k| harmonic_power(&pcm[N..pcm.len() - N], f0 * k as f32) as f32)
                        .collect()
                };
                let plain = powers(&shifted);
                let before = normalized(&plain);
                let odd = |p: &[f32]| p.iter().step_by(2).sum::<f32>();
                for strength in [0.5, 1.] {
                    let mut out = vec![[0.; 2]; VOICED_LEN];
                    correct_vocal_envelope(&original, &shifted, |_| ratio, strength, &mut out);
                    let wet = powers(&out);
                    let gain = wet[0] / plain[0];
                    let after = normalized(&wet);
                    let delta = (odd(&before) - odd(&after)).abs();
                    let err = l1(&after, &target) / l1(&before, &target);
                    assert!(
                        (0.25..=4.).contains(&gain) && delta < 0.2 && err < 1.,
                        "{hz}->{f0} strength {strength}: fundamental power x{gain}, odd fraction change {delta}, relative vowel error {err}"
                    );
                    let mid = &out[N..2 * N];
                    let energy: f32 = mid.iter().map(|x| x[0].powi(2)).sum();
                    let lag = (24..=700)
                        .find(|&lag| {
                            mid.iter()
                                .zip(&out[N + lag..])
                                .map(|(a, b)| (a[0] - b[0]).powi(2))
                                .sum::<f32>()
                                < 0.05 * energy
                        })
                        .expect("no repeating period");
                    assert!(
                        (lag as f32 - TEST_RATE / f0).abs() < 4.,
                        "{hz}->{f0}: lag {lag}"
                    );
                }
            }
        }
    }

    #[test]
    fn low_fundamentals_do_not_lock_to_the_zero_lag_shoulder() {
        for hz in [40., 80., 110.] {
            let tone = std::array::from_fn(|i| (TAU * hz * i as f32 / 6000.).sin());
            let (score, estimate) = periodicity(&tone, &tone);
            assert!(score > VOICING_HIGH && (estimate - hz).abs() < 2.);
        }
    }

    #[test]
    fn octave_down_limits_noise_above_the_shifted_vowel() {
        let centers = [600., 1500., 2500.];
        let original = synth_voiced(220., 1., centers);
        let mut shifted = synth_voiced(110., 0.5, centers);
        let mut noise = Lcg(5678);
        for frame in &mut shifted {
            for x in frame {
                *x += 0.005 * noise.next();
            }
        }
        let mut out = vec![[0.; 2]; VOICED_LEN];
        correct_vocal_envelope(&original, &shifted, |_| 0.5, 1., &mut out);
        // 200 ms: integer cycles at each midpoint between partials.
        let floor = |pcm: &[[f32; 2]]| {
            (37..72)
                .map(|k| harmonic_power(&pcm[1200..10800], 55. + 110. * k as f32))
                .sum::<f64>()
        };
        assert!(floor(&out) < 4. * floor(&shifted));
    }

    #[test]
    fn glide_across_low_lag_limit_and_unvoiced_gap() {
        let n = 48_000;
        let mut phase = 0_f32;
        let mut rng = Lcg(9876);
        let mut original = Vec::with_capacity(n);
        let mut shifted = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 / TEST_RATE;
            phase += TAU * (48. - 16. * t) / TEST_RATE;
            let voiced = (((t - 0.27).abs() - 0.08) / 0.04).clamp(0., 1.);
            let noise = 0.006 * rng.next() * (1. - voiced);
            let sample = |p: f32| [noise + voiced * (0.05 * p.sin() + 0.03 * (6. * p).sin()); 2];
            original.push(sample(2. * phase));
            shifted.push(sample(phase));
        }
        let mut out = vec![[0.; 2]; n];
        correct_vocal_envelope(&original, &shifted, |_| 0.5, 1., &mut out);
        assert!(max_abs_diff(&out[3000..6000], &shifted[3000..6000]) > 0.005);
        assert!(max_abs_diff(&out[12000..14000], &shifted[12000..14000]) < 1e-5);
        assert!(out.windows(2).all(|p| (p[1][0] - p[0][0]).abs() < 0.025));
    }

    #[test]
    fn upward_shift_limits_interharmonic_noise() {
        let centers = [600., 1500., 2500.];
        let original = synth_voiced(220., 1., centers);
        let mut shifted = synth_voiced(440., 2., centers);
        let mut noise = Lcg(12345);
        for frame in &mut shifted {
            for x in frame {
                *x += 0.005 * noise.next();
            }
        }
        let mut out = vec![[0.; 2]; VOICED_LEN];
        correct_vocal_envelope(&original, &shifted, |_| 2., 1., &mut out);
        // 150 ms contains integer cycles of the harmonics and probes.
        let floor = |pcm: &[[f32; 2]], count| {
            (0..count)
                .map(|k| harmonic_power(&pcm[2400..9600], 220. + 440. * k as f32))
                .sum::<f64>()
        };
        for (count, limit) in [(1, 4.), (12, 9.)] {
            let boost = floor(&out, count) / floor(&shifted, count);
            assert!(boost < limit, "{count} probes: power x{boost}");
        }
        assert!(max_abs_diff(&out, &shifted) > 0.01);
    }

    #[test]
    fn recovers_formants_an_octave_up_and_down_while_retaining_pitch() {
        for centers in [[600., 1500., 2500.], [360., 2200., 3000.]] {
            check_vowel(centers);
        }
    }

    #[test]
    fn resolves_closely_spaced_formants() {
        for centers in [[450., 800., 2200.], [500., 900., 2500.]] {
            let original = synth_voiced(120.0, 1.0, centers);
            for &(ratio, shifted_f0) in &[(2.0f32, 240.0f32), (0.5f32, 60.0f32)] {
                let shifted = synth_voiced(shifted_f0, ratio, centers);
                check_shift(&original, &shifted, 120.0, ratio, shifted_f0, 0.02);
            }
        }
    }

    #[test]
    fn recovers_formants_at_40hz_shifted_from_80hz_in_both_directions() {
        for centers in [[600., 1500., 2500.], [360., 2200., 3000.]] {
            let original = synth_voiced(80.0, 1.0, centers);
            let shifted = synth_voiced(40.0, 0.5, centers);
            check_shift(&original, &shifted, 80.0, 0.5, 40.0, 0.05);
            let original = synth_voiced(40.0, 1.0, centers);
            let shifted = synth_voiced(80.0, 2.0, centers);
            check_shift(&original, &shifted, 40.0, 2.0, 80.0, 0.05);
        }
    }

    #[test]
    fn voicing_spans_40hz_and_noise_stays_below_the_gate() {
        const { assert!(MAX_LAG < DECIM_LEN) };
        const { assert!(MIN_LAG <= MAX_LAG) };
        let voiced40 = synth_voiced(40.0, 1.0, [600., 1500., 2500.]);
        let voiced80 = synth_voiced(80.0, 1.0, [600., 1500., 2500.]);
        for src in [&voiced40, &voiced80] {
            let mut l = [0.0f32; DECIM_LEN];
            let mut r = [0.0f32; DECIM_LEN];
            decimate_frame(src, 2048, VOICED_LEN, &mut l, &mut r);
            assert!(voicing(periodicity(&l, &r).0) == 1.0);
        }
        let n = 8192;
        let (lowpass, _) = noise_pair(n);
        let (mut h0, mut h1) = (Lcg(0x1357_9bdf), Lcg(0x2468_ace1));
        let white: Vec<[f32; 2]> = (0..n).map(|_| [h0.next(), h1.next()]).collect();
        for src in [&lowpass, &white] {
            for start in [0isize, 2048, 4096, 6144] {
                let mut l = [0.0f32; DECIM_LEN];
                let mut r = [0.0f32; DECIM_LEN];
                decimate_frame(src, start, n, &mut l, &mut r);
                let v = voicing(periodicity(&l, &r).0);
                assert!(
                    v == 0.0,
                    "noise frame at {start} opened the voicing gate: {v}"
                );
            }
        }
    }

    struct Lcg(u32);

    impl Lcg {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
        }
    }

    fn rms(x: &[[f32; 2]]) -> f32 {
        let e: f32 = x.iter().map(|f| 0.5 * (f[0] * f[0] + f[1] * f[1])).sum();
        (e / x.len().max(1) as f32).sqrt()
    }

    fn high_ratio(x: &[[f32; 2]]) -> f32 {
        let (mut e, mut d) = (0.0f32, 0.0f32);
        for i in 1..x.len() {
            for c in 0..2 {
                e += x[i][c] * x[i][c];
                let delta = x[i][c] - x[i - 1][c];
                d += delta * delta;
            }
        }
        (d / e.max(1e-20)).sqrt()
    }

    fn noise_pair(n: usize) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
        let mut a = Lcg(0x1234_5678);
        let mut b = Lcg(0x9e37_79b9);
        let mut lp = [0.0f32; 2];
        let mut original = vec![[0.0f32; 2]; n];
        let mut shifted = vec![[0.0f32; 2]; n];
        for i in 0..n {
            // Test signal: the indexed loop is kept as written so the values are unchanged.
            #[allow(clippy::needless_range_loop)]
            for ch in 0..2 {
                let x = a.next();
                lp[ch] += 0.08 * (x - lp[ch]);
                original[i][ch] = 1.7 * lp[ch];
                shifted[i][ch] = 0.34 * b.next();
            }
        }
        (original, shifted)
    }

    #[test]
    fn unvoiced_noise_is_left_unchanged() {
        let n = 8192;
        let (original, shifted) = noise_pair(n);
        assert!(high_ratio(&shifted) > 2.0 * high_ratio(&original));
        let mut output = vec![[0.0f32; 2]; n];
        correct_vocal_envelope(&original, &shifted, |_| 2.0, 1.0, &mut output);
        let diff: Vec<[f32; 2]> = output
            .iter()
            .zip(&shifted)
            .map(|(o, s)| [o[0] - s[0], o[1] - s[1]])
            .collect();
        let rel = rms(&diff) / rms(&shifted);
        assert!(
            rel < 1e-3,
            "unvoiced noise changed: relative RMS error {rel}"
        );
        let tilt_ratio = high_ratio(&output) / high_ratio(&shifted);
        assert!(
            (tilt_ratio - 1.0).abs() < 1e-2,
            "unvoiced tilt changed: {tilt_ratio}"
        );

        // White noise on both stems must not open the long-lag voicing gate.
        let (mut g0, mut g1) = (Lcg(0x1357_9bdf), Lcg(0x2468_ace1));
        let white_a: Vec<[f32; 2]> = (0..n).map(|_| [g0.next(), g1.next()]).collect();
        let (mut g2, mut g3) = (Lcg(0x0bad_f00d), Lcg(0xfeed_beef));
        let white_b: Vec<[f32; 2]> = (0..n).map(|_| [g2.next(), g3.next()]).collect();
        let mut white_out = vec![[0.0f32; 2]; n];
        correct_vocal_envelope(&white_a, &white_b, |_| 0.5, 1.0, &mut white_out);
        let white_diff: Vec<[f32; 2]> = white_out
            .iter()
            .zip(&white_b)
            .map(|(o, s)| [o[0] - s[0], o[1] - s[1]])
            .collect();
        let white_rel = rms(&white_diff) / rms(&white_b);
        assert!(
            white_rel < 1e-3,
            "white noise changed: relative RMS error {white_rel}"
        );
    }

    fn max_abs_diff(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x[0] - y[0]).abs().max((x[1] - y[1]).abs()))
            .fold(0.0, f32::max)
    }

    #[test]
    fn bypass_cases_are_transparent_and_mismatch_uses_common_prefix() {
        let original: Vec<[f32; 2]> = (0..137)
            .map(|i| {
                [
                    0.2 * (i as f32 * 0.17).sin(),
                    -0.1 * (i as f32 * 0.11).cos(),
                ]
            })
            .collect();
        let shifted: Vec<[f32; 2]> = (0..137)
            .map(|i| {
                [
                    0.3 * (i as f32 * 0.29).sin(),
                    0.15 * (i as f32 * 0.07).cos(),
                ]
            })
            .collect();
        // Invalid strength bypasses the whole call with an exact copy.
        for strength in [0.0f32, -0.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut output = vec![[99.0f32; 2]; original.len()];
            correct_vocal_envelope(&original, &shifted, |_| 2.0, strength, &mut output);
            assert_eq!(output, shifted, "strength {strength}");
        }
        // Unity or invalid per-window ratios reconstruct the window unchanged.
        for ratio in [
            1.0f32,
            1.0 + 5e-7,
            f32::NAN,
            0.0,
            -1.0,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ] {
            let mut output = vec![[99.0f32; 2]; original.len()];
            correct_vocal_envelope(&original, &shifted, |_| ratio, 1.0, &mut output);
            let diff = max_abs_diff(&output, &shifted);
            assert!(
                diff < 1e-4,
                "ratio {ratio}: unity/invalid window changed by {diff}"
            );
        }

        let mut mismatch = vec![[99.0f32; 2]; 120];
        correct_vocal_envelope(
            &original[..137],
            &shifted[..91],
            |_| 1.0,
            1.07,
            &mut mismatch,
        );
        let prefix_diff = max_abs_diff(&mismatch[..91], &shifted[..91]);
        assert!(
            prefix_diff < 1e-4,
            "unity-ratio mismatch prefix changed by {prefix_diff}"
        );
        assert!(mismatch[91..].iter().all(|f| *f == [0.0; 2]));

        let mut bypass_mismatch = vec![[99.0f32; 2]; 120];
        correct_vocal_envelope(
            &original[..137],
            &shifted[..91],
            |_| 0.5,
            0.0,
            &mut bypass_mismatch,
        );
        assert_eq!(&bypass_mismatch[..91], &shifted[..91]);
        assert!(bypass_mismatch[91..].iter().all(|f| *f == [0.0; 2]));

        let mut processed_mismatch = vec![[99.0f32; 2]; 120];
        correct_vocal_envelope(
            &original[..137],
            &shifted[..91],
            |_| 2.0,
            1.0,
            &mut processed_mismatch,
        );
        assert!(processed_mismatch.iter().flatten().all(|v| v.is_finite()));
        assert!(processed_mismatch[91..].iter().all(|f| *f == [0.0; 2]));

        let mut dirty = original.clone();
        dirty[0] = [f32::NAN, f32::INFINITY];
        dirty[1] = [f32::from_bits(1), -f32::from_bits(1)];
        let mut cleaned = vec![[5.0f32; 2]; dirty.len()];
        correct_vocal_envelope(&original, &dirty, |_| 2.0, 0.0, &mut cleaned);
        assert_eq!(cleaned[0], [0.0, 0.0]);
        assert_eq!(cleaned[1], [0.0, 0.0]);
        assert_eq!(&cleaned[2..], &dirty[2..]);
        assert!(cleaned.iter().flatten().all(|v| v.is_finite()));

        let mut dirty_original = original.clone();
        dirty_original[3] = [f32::NAN, f32::from_bits(1)];
        let mut processed = vec![[5.0f32; 2]; dirty.len()];
        correct_vocal_envelope(&dirty_original, &dirty, |_| 2.0, 1.0, &mut processed);
        assert!(
            processed
                .iter()
                .flatten()
                .all(|v| v.is_finite() && (*v == 0.0 || v.is_normal()))
        );
    }

    #[test]
    fn pitch_curve_is_sampled_at_clamped_window_centers_and_gates_windows() {
        let n = 3000;
        let original_all = synth_voiced(120.0, 1.0, [600., 1500., 2500.]);
        let shifted_all = synth_voiced(240.0, 2.0, [600., 1500., 2500.]);
        let original = &original_all[..n];
        let shifted = &shifted_all[..n];
        let seen = RefCell::new(Vec::new());
        let mut output = vec![[0.0f32; 2]; n];
        correct_vocal_envelope(
            original,
            shifted,
            |center| {
                seen.borrow_mut().push(center);
                2.0
            },
            1.0,
            &mut output,
        );
        let last = (n - 1) / HOP;
        let expected: Vec<usize> = (0..=(last + 3))
            .map(|k| {
                let start = (k as isize - 3) * HOP as isize;
                (start + (N / 2) as isize).clamp(0, n as isize - 1) as usize
            })
            .collect();
        assert_eq!(*seen.borrow(), expected);
        assert!(expected.contains(&0) && expected.last() == Some(&(n - 1)));
        assert!(output.iter().flatten().all(|v| v.is_finite()));
        assert!(rms(&output) <= MAX_GAIN * rms(shifted));

        let make = |center: usize| match center % 3 {
            0 => 2.0f32,
            1 => 1.0,
            _ => f32::NAN,
        };
        let mut curved = vec![[7.0f32; 2]; n];
        let mut curved_repeat = vec![[9.0f32; 2]; n];
        correct_vocal_envelope(original, shifted, make, 1.0, &mut curved);
        correct_vocal_envelope(original, shifted, make, 1.0, &mut curved_repeat);
        assert!(curved == curved_repeat);
        assert!(curved.iter().flatten().all(|v| v.is_finite()));

        let mut unity = vec![[7.0f32; 2]; n];
        correct_vocal_envelope(original, shifted, |_| 1.0, 1.0, &mut unity);
        let diff = max_abs_diff(&unity, shifted);
        assert!(diff < 1e-4, "unity curve was not transparent: {diff}");
    }

    #[test]
    fn scratch_is_fixed_bounded_and_short_or_mismatched_buffers_are_safe() {
        assert!(std::mem::size_of::<Scratch>() <= 80 * 1024);
        assert_eq!(N % HOP, 0);
        assert_eq!(N % DECIM, 0);
        for &len in &[0usize, 1, 17, HOP - 1, HOP, N - 1, N, N + HOP + 3] {
            let mut original = vec![[0.0f32; 2]; len];
            let mut shifted = vec![[0.0f32; 2]; len];
            for i in 0..len {
                let t = i as f32 / TEST_RATE;
                original[i] = [0.2 * (TAU * 120.0 * t).sin(), 0.1];
                shifted[i] = [0.2 * (TAU * 240.0 * t).sin(), 0.1];
            }
            let mut output = vec![[77.0f32; 2]; len + 5];
            correct_vocal_envelope(&original, &shifted, |_| 2.0, 1.0, &mut output);
            assert!(
                output
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite() && (*v == 0.0 || v.is_normal()))
            );
            assert!(output[len..].iter().all(|f| *f == [0.0; 2]));
        }

        let original = vec![[0.1f32; 2]; 129];
        let shifted = vec![[0.1f32; 2]; 65];
        let mut output = vec![[9.0f32; 2]; 17];
        correct_vocal_envelope(&original, &shifted, |_| 2.0, 1.0, &mut output);
        assert!(output.iter().flatten().all(|v| v.is_finite()));
    }
}
