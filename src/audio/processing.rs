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

// Include original samples and 15 or 31 fractional phases. Zero-extension at
// both ends also measures ringing just outside the printed interval.
const R: usize = 48;
type Bank<const N: usize> = [[f64; 2 * R]; N];

fn bank<const N: usize>() -> Bank<N> {
    std::array::from_fn(|phase| {
        std::array::from_fn(|i| {
            let x = i as f64 + 1. - R as f64 - (phase + 1) as f64 / (N + 1) as f64;
            let a = PI * x / R as f64;
            sinc(x) * (0.42 + 0.5 * a.cos() + 0.08 * (2. * a).cos())
        })
    })
}

#[cfg(test)]
thread_local! {
    static PHASES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn peak_interpolation_bound() {
    // Re-express h·x using the two central samples and the 94 second
    // differences. Eliminate the outer samples inwards with
    // x[i] = 2*x[i+1] - x[i+2] + Δ²x[i] (and its mirror).
    for mut h in bank::<15>().into_iter().chain(bank::<31>()) {
        assert!(h.iter().map(|x| x.abs()).sum::<f64>() < 4.);
        let mut curvature = 0.;
        for _ in 0..2 {
            for i in 0..R - 1 {
                curvature += h[i].abs();
                h[i + 1] += 2. * h[i];
                h[i + 2] -= h[i];
            }
            h.reverse();
        }
        assert!(h[R - 1].abs() + h[R].abs() < 1.0000007);
        assert!(curvature < 0.608);
    }
}

#[test]
fn delivery_peak_work() {
    // Count fractional stereo convolutions, not wall time. A smooth,
    // decaying tone has relatively few contenders for the maximum.
    let words: Vec<_> = (0..48000)
        .map(|i| {
            let t = i as f64 / 48000.;
            let x = (6e6 * (1. - t) * (440. * 2. * PI * t).sin()) as i32;
            [x, -x / 2]
        })
        .collect();
    PHASES.set(0);
    assert!(true_peak(&words) > 0.7);
    let delivery = PHASES.get();
    let audio: Vec<_> = words
        .iter()
        .map(|w| w.map(|x| x as f32 / super::PCM))
        .collect();
    PHASES.set(0);
    peaks(&audio, &bank::<15>(), &mut vec![0.; words.len() / MS]);
    let limiter = PHASES.get();
    println!("delivery: {delivery}, limiter: {limiter}");
    assert!(delivery < words.len() * 31 / 50);
    assert!(limiter < words.len() * 15 / 5);
}

fn peaks<const N: usize>(audio: &[Stereo], filters: &Bank<N>, blocks: &mut [f64]) {
    // One output for a whole-file maximum, otherwise one per limiter block.
    // Start with sample peaks: fractional phases only need to beat those.
    let mut maximum = 0_f64;
    let mut curvature = vec![0_f64; audio.len().div_ceil(MS) + 2];
    for (i, chunk) in audio.chunks(MS).enumerate() {
        let mut sample = 0_f64;
        for frame in chunk {
            sample = sample.max(frame[0].abs().max(frame[1].abs()) as f64);
        }
        maximum = maximum.max(sample);
        if blocks.len() > 1 {
            blocks[i] = sample;
        }
        // Group triples by their first sample, including across seams.
        let start = i * MS;
        let mut delta = 0_f64;
        for triple in audio[start..(start + MS + 2).min(audio.len())].windows(3) {
            for ch in 0..2 {
                let d = triple[0][ch] as f64 - 2. * triple[1][ch] as f64 + triple[2][ch] as f64;
                delta = delta.max(d.abs());
            }
        }
        curvature[i] = delta;
    }
    if blocks.len() == 1 {
        blocks[0] = maximum;
    }
    if maximum == 0. {
        return;
    }
    for end in 0..audio.len() + 2 * R - 1 {
        let start = (end + 1).saturating_sub(2 * R);
        let input = &audio[start..(end + 1).min(audio.len())];
        let offset = (2 * R).saturating_sub(end + 1);
        let n = end.saturating_sub(R).min(audio.len() - 1);
        let index = if blocks.len() == 1 { 0 } else { n / MS };
        let top = &mut blocks[index];
        if input.len() == 2 * R {
            // See peak_interpolation_bound: each phase is a weighted sum
            // of the central pair and second differences. Use conservative
            // L1 bounds for both groups. A 96-frame window touches at most
            // three 48-frame groups. Include extra roundoff slack relative
            // to the largest sample (96 f64 products/adds, tap L1 < 4).
            let i = start / MS;
            let delta = curvature[i].max(curvature[i + 1]).max(curvature[i + 2]);
            let center = input[R - 1]
                .iter()
                .chain(&input[R])
                .fold(0_f32, |p, x| p.max(x.abs()));
            if 1.000001 * center as f64 + 0.61 * delta + 1e-10 * maximum <= *top {
                continue;
            }
        }
        if input.iter().all(|pair| *pair == [0.; 2]) {
            continue;
        }
        for taps in filters {
            #[cfg(test)]
            PHASES.set(PHASES.get() + 1);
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

/// Delivery measures a denser grid than the layer limiter. PCM24 converts
/// exactly to f32, including the most negative word.
pub(super) fn true_peak(words: &[[i32; 2]]) -> f64 {
    if words.is_empty() {
        return 0.;
    }
    let audio: Vec<_> = words
        .iter()
        .map(|w| w.map(|x| x as f32 / super::PCM))
        .collect();
    let mut peak = [0.];
    peaks(&audio, &bank::<31>(), &mut peak);
    peak[0]
}

#[derive(Clone, Copy)]
pub(super) struct Reduction {
    /// The lowest gain any frame got, `trim` included.
    pub minimum_gain: f64,
    /// Frames the limiter turned down; `trim` alone does not count.
    pub frames: usize,
    /// The last small correction, the same for the whole file.
    pub trim: f64,
}

impl Reduction {
    pub const NONE: Self = Self {
        minimum_gain: 1.,
        frames: 0,
        trim: 1.,
    };

    pub fn trim(&mut self, gain: f64) {
        self.minimum_gain *= gain;
        self.trim *= gain;
    }
}

pub(super) fn limit(audio: &mut [Stereo], ceiling: f64) -> Reduction {
    if audio.is_empty() {
        return Reduction::NONE;
    }
    let filters = bank::<15>();
    let mut blocks = vec![0.; audio.len().div_ceil(MS)];
    peaks(audio, &filters, &mut blocks);
    if blocks.iter().all(|&peak| peak <= ceiling) {
        return Reduction::NONE;
    }
    // Small reconstruction/rounding margin. Anticipate each hot block
    // over 5 ms; reach its gain before its first sample and hold through it.
    let target = ceiling * 0.995;
    let mut gain = 1_f64;
    let mut reduction = Reduction::NONE;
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
            if g < 1. {
                reduction.minimum_gain = reduction.minimum_gain.min(g as f64);
                reduction.frames += 1;
            }
            frame[0] *= g;
            frame[1] *= g;
        }
        gain = next;
    }
    // Gain modulation can move intersample extrema. One final linked
    // constant correction preserves the envelope without iteration.
    let mut global = [0.];
    peaks(audio, &filters, &mut global);
    let [peak] = global;
    if peak > target {
        reduction.trim((target / peak) as f32 as f64);
        for x in audio.iter_mut().flatten() {
            *x *= (target / peak) as f32;
        }
    }
    reduction
}

#[cfg(test)]
mod tests;

#[test]
fn delivery_peak_bound_and_edges() {
    // A half-word of error at each tap can add less than two words.
    for taps in bank::<31>() {
        assert!(taps.iter().map(|x| x.abs()).sum::<f64>() < 4.);
    }
    let mut edge = vec![[0, 0]; 100];
    edge[0][1] = 6_000_000;
    edge[1][1] = 6_000_000;
    let p = true_peak(&edge);
    assert!(p > 6_000_000. / super::PCM as f64);
    edge.reverse();
    for frame in &mut edge {
        frame.swap(0, 1);
    }
    assert!((p - true_peak(&edge)).abs() < 1e-12);
}
