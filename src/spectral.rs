use std::f64::consts::TAU;
use std::ops::{Add, Mul, Sub};

const N: usize = 2048;
const HALF: usize = N / 2;
const HOP: usize = 256;
const STEP: f64 = TAU * HOP as f64 / N as f64;

#[derive(Clone, Copy, Default)]
struct C(f64, f64);

impl C {
    fn cis(angle: f64) -> Self {
        let (s, c) = angle.sin_cos();
        Self(c, s)
    }

    fn conj(self) -> Self {
        Self(self.0, -self.1)
    }

    fn power(self) -> f64 {
        self.0 * self.0 + self.1 * self.1
    }

    fn unit(self) -> Self {
        let length = self.power().sqrt();
        if length > 1e-30 {
            Self(self.0 / length, self.1 / length)
        } else {
            Self(1.0, 0.0)
        }
    }
}

impl Add for C {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1)
    }
}

impl Sub for C {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0, self.1 - rhs.1)
    }
}

impl Mul for C {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self(
            self.0 * rhs.0 - self.1 * rhs.1,
            self.0 * rhs.1 + self.1 * rhs.0,
        )
    }
}

// Both directions are unscaled. The single 1/N factor lives in overlap-add.
fn fft(x: &mut [C], roots: &[C], inverse: bool) {
    for i in 0..N {
        let j = i.reverse_bits() >> (usize::BITS - N.trailing_zeros());
        if i < j {
            x.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= N {
        let stride = N / size;
        for block in x.chunks_exact_mut(size) {
            let (a, b) = block.split_at_mut(size / 2);
            for j in 0..size / 2 {
                let w = roots[j * stride];
                let t = b[j] * if inverse { w.conj() } else { w };
                b[j] = a[j] - t;
                a[j] = a[j] + t;
            }
        }
        size *= 2;
    }
}

type Pair = [C; 2];

fn correlation(a: Pair, b: Pair) -> C {
    a[0] * b[0].conj() + a[1] * b[1].conj()
}

struct Plan {
    roots: Vec<C>,
    window: Vec<f64>,
    work: Vec<C>,
}

impl Plan {
    fn new() -> Self {
        Self {
            roots: (0..HALF)
                .map(|i| C::cis(-TAU * i as f64 / N as f64))
                .collect(),
            window: (0..N)
                .map(|i| 0.5 - 0.5 * (TAU * i as f64 / N as f64).cos())
                .collect(),
            work: vec![C::default(); N],
        }
    }

    fn analyze(&mut self, input: &[[f32; 2]], center: i64, reverse: bool, bins: &mut [Pair]) {
        // Pack two real transforms into one complex FFT. Circularly shift the
        // window so bin phases refer to its center, not its left edge.
        for i in 0..N {
            let j = (center + i as i64 - HALF as i64) as usize;
            let mut z = C::default();
            if j < input.len() {
                let [l, r] = input[if reverse { input.len() - 1 - j } else { j }];
                let w = self.window[i];
                z = C(l as f64 * w, r as f64 * w);
            }
            self.work[(i + HALF) % N] = z;
        }
        fft(&mut self.work, &self.roots, false);
        for (k, pair) in bins.iter_mut().enumerate() {
            let a = self.work[k];
            let b = self.work[(N - k) % N].conj();
            *pair = [(a + b) * C(0.5, 0.0), (a - b) * C(0.0, -0.5)];
        }
    }

    fn add(&mut self, output: &mut [[f32; 2]], center: i64, weight: f64) {
        fft(&mut self.work, &self.roots, true);
        // Periodic Hann squared sums to 3 across eight overlaps, including
        // the boundary frames whose centers are outside the requested clip.
        for i in 0..N {
            let j = (center + i as i64 - HALF as i64) as usize;
            if let Some(out) = output.get_mut(j) {
                let z = self.work[(i + HALF) % N];
                let scale = self.window[i] * weight / (3.0 * N as f64);
                out[0] += (z.0 * scale) as f32;
                out[1] += (z.1 * scale) as f32;
            }
        }
    }
}

fn peaks(power: &[f64], indices: &mut Vec<usize>) {
    indices.clear();
    let floor = power.iter().copied().fold(0.0, f64::max) * 1e-12;
    for k in 0..=HALF {
        if power[k] > floor
            && (k == 0 || power[k] > power[k - 1])
            && (k == HALF || power[k] >= power[k + 1])
        {
            indices.push(k);
        }
    }
}

// Subdivide only fast passages. The map is monotone; a frame between
// consecutive centers is at most N/8 from one of them (Hann >= 0.85).
// Halving to single output samples bounds work even on sharp ramps.
fn next_center(center: i64, source: i64, position: impl Fn(i64) -> i64) -> i64 {
    let mut step = HOP as i64;
    while step > 1 && position(center + step).abs_diff(source) > (N / 4) as u64 {
        step /= 2;
    }
    center + step
}

pub(crate) fn synthesize(
    input: &[[f32; 2]],
    output: &mut [[f32; 2]],
    reverse: bool,
    map: impl Fn(usize) -> (f64, f64),
) {
    if input.is_empty() || output.is_empty() {
        return;
    }
    let last = output.len() - 1;
    let slope_in = map(last.min(1)).0 - map(0).0;
    let slope_out = map(last).0 - map(last.saturating_sub(1)).0;
    let mut plan = Plan::new();
    let mut now = vec![[C::default(); 2]; HALF + 1];
    let mut nearby = now.clone();
    // Indexed by source bin, not destination: retain both channel phases
    // even when neighboring peaks cross after a change of pitch.
    let mut previous = now.clone();
    let mut power = vec![0.0; HALF + 1];
    let mut indices = Vec::with_capacity(HALF + 1);
    let mut last_source = None;
    let position = |center: i64| {
        let index = center.clamp(0, last as i64) as usize;
        let slope = if center < 0 { slope_in } else { slope_out };
        let source = map(index).0 + (center - index as i64) as f64 * slope;
        if source.is_finite() {
            source.round() as i64
        } else {
            // Use the out-of-range skip path; casting NaN would select frame zero.
            i64::MIN
        }
    };
    let mut prior = -(HALF as i64);
    let mut next = next_center(prior, position(prior), position);
    while next < (output.len() + HALF) as i64 {
        let center = next;
        let source = position(center);
        next = next_center(center, source, position);
        // Trapezoidal overlap weights reduce to the old factor at unit speed.
        let weight = (next - prior) as f64 / (2 * HOP) as f64;
        let step = STEP * (center - prior) as f64 / HOP as f64;
        // Skipped centers still delimit the next frame's overlap weight.
        prior = center;
        let ratio = map(center.clamp(0, last as i64) as usize).1;
        if !ratio.is_finite() || source < -(HALF as i64) || source > (input.len() + HALF) as i64 {
            previous.fill([C::default(); 2]);
            last_source = None;
            continue;
        }
        let ratio = ratio.clamp(1.0 / 256.0, 256.0);
        // Always measure over a fixed local hop, independent of map speed.
        // Reuse the exact previous analysis for unit-speed passages. This
        // also makes an unshifted unit-speed map phase-transparent at edges.
        let reuse = last_source == Some(source - HOP as i64);
        let sign = if !reuse && source < (input.len() / 2) as i64 {
            1
        } else {
            -1
        };
        if reuse {
            std::mem::swap(&mut nearby, &mut now);
        } else {
            plan.analyze(input, source + sign * HOP as i64, reverse, &mut nearby);
        }
        plan.analyze(input, source, reverse, &mut now);
        last_source = Some(source);
        plan.work.fill(C::default());
        for (p, pair) in power.iter_mut().zip(&now) {
            *p = pair[0].power() + pair[1].power();
        }
        peaks(&power, &mut indices);
        if indices.is_empty() {
            previous.fill([C::default(); 2]);
            continue;
        }
        let mut lo = 0;
        for (i, &peak) in indices.iter().enumerate() {
            let hi = indices
                .get(i + 1)
                .map_or(HALF + 1, |next| (peak + next) / 2 + 1);
            let delta = correlation(nearby[peak], now[peak]);
            let expected = peak as f64 * STEP * sign as f64;
            let residual = delta * C::cis(-expected);
            let frequency = peak as f64 + residual.1.atan2(residual.0) / (STEP * sign as f64);
            let target = frequency * ratio;
            let phase = correlation(previous[peak], now[peak]);
            let rotation = if phase.power() > 1e-30 {
                phase.unit() * C::cis(target * step)
            } else {
                C(1.0, 0.0)
            };
            // Translate the whole region by an integer number of bins; the
            // fractional remainder is carried by the peak's phase advance.
            let shift = (target - frequency).round() as i64;
            for k in lo..hi {
                let [l, r] = now[k].map(|z| z * rotation);
                previous[k] = [l, r];
                let dest = k as i64 + shift;
                if (ratio > 1.0 && target.abs() > HALF as f64) || dest.abs() > HALF as i64 {
                    continue;
                }
                // Rebuild conjugate pairs, folding negative offsets across
                // DC. Pack left + i*right for one inverse transform.
                let a = dest.rem_euclid(N as i64) as usize;
                let b = (N - a) % N;
                let weight = if k == 0 || k == HALF { 0.5 } else { 1.0 };
                plan.work[a] = plan.work[a] + C(l.0 - r.1, l.1 + r.0) * C(weight, 0.0);
                plan.work[b] = plan.work[b] + C(l.0 + r.1, r.0 - l.1) * C(weight, 0.0);
            }
            lo = hi;
        }
        plan.add(output, center, weight);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const RATE: usize = 48000;

    #[test]
    fn nonfinite_positions_do_not_render_frame_zero() {
        let input = vec![[1., -0.5]; N];
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut out = vec![[0.; 2]; N];
            synthesize(&input, &mut out, false, |_| (bad, 1.));
            assert!(out.iter().all(|p| *p == [0.; 2]));
        }
    }

    #[test]
    fn skipped_centers_do_not_boost_the_next_window() {
        let input = vec![[1., -0.5]; 3 * N];
        let mut out = vec![[0.; 2]; 2 * N];
        synthesize(&input, &mut out, false, |i| {
            ((i + HALF) as f64, if i < N { f64::NAN } else { 1. })
        });
        // At the first valid center, half the symmetric Hann² sum plus
        // half the central contribution remains: (3 + 1) / (2 * 3).
        assert!((out[N][0] - 2. / 3.).abs() < 1e-5);
        assert!((out[N][1] + 1. / 3.).abs() < 1e-5);
    }

    #[test]
    fn compressed_impulse() {
        let mut input = vec![[0.0; 2]; 65536];
        input[18432] = [1.0; 2];
        let mut out = vec![[0.0; 2]; 4096];
        synthesize(&input, &mut out, false, |i| (16.0 * i as f64, 1.0));
        let peak = out.iter().flatten().map(|x| x.abs()).fold(0.0, f32::max);
        assert!((0.001..=1.).contains(&peak), "peak {peak}");
    }

    #[test]
    fn compression_coverage_and_edges() {
        for (len, curve) in [(4096, false), (4096, true), (256, false)] {
            let mut input = vec![[0.; 2]; 65536];
            let position = |i: i64| {
                let u = i as f64 / len as f64;
                (65536. * if curve { u * (0.5 + 0.5 * u) } else { u }).round() as i64
            };
            let mut center = 0;
            let mut plan = Plan::new();
            // Check the actual weighted input of every analysis window, not
            // just the distance between centers. Reverse mirrors the mask.
            input.fill([1.; 2]);
            let mut covered = vec![false; input.len()];
            let mut bins = vec![[C::default(); 2]; HALF + 1];
            while center <= len {
                let s = position(center);
                plan.analyze(&input, s, false, &mut bins);
                fft(&mut plan.work, &plan.roots, true);
                for (i, z) in plan.work.iter().enumerate() {
                    let j = s + ((i + HALF) % N) as i64 - HALF as i64;
                    if let Some(hit) = covered.get_mut(j as usize) {
                        *hit |= z.0 > 0.8 * N as f64;
                    }
                }
                center = next_center(center, s, position);
            }
            assert!(covered.into_iter().all(|hit| hit));
            input.fill([0.; 2]);
            for j in [0, 1, 18431, 18432, 18688, 65535] {
                input[j] = [1.; 2];
                let mut out = vec![[0.; 2]; len as usize];
                synthesize(&input, &mut out, j % 2 == 1, |i| {
                    (position(i as i64) as f64, 1.)
                });
                assert!(out.iter().flatten().all(|x| x.abs() <= 1.));
                for ch in 0..2 {
                    assert!(
                        out.iter().any(|p| p[ch].abs() > 1e-6),
                        "{len} {curve} {j} {ch}"
                    );
                }
                input[j] = [0.; 2];
            }
        }
    }

    #[test]
    fn gain_across_hop_transitions() {
        // Padded unity DC isolates overlap gain as the hop switches
        // 256 -> 32 -> 256. Check every sample, including both changes.
        let input = vec![[1., -0.5]; 19 * N];
        let mut out = vec![[0.; 2]; 3 * N];
        synthesize(&input, &mut out, false, |i| {
            let fast = i.saturating_sub(N).min(N);
            ((HALF + i + 15 * fast) as f64, 1.)
        });
        for (i, &[l, r]) in out.iter().enumerate().skip(HALF).take(2 * N) {
            assert!(
                (l - 1.).abs() < 0.03 && (2. * r + 1.).abs() < 0.03,
                "{i}: {l} {r}"
            );
        }
    }

    #[test]
    fn compressed_tone_keeps_pitch_and_level() {
        let mut out = vec![[0.; 2]; 16384];
        synthesize(&tone(out.len() * 16), &mut out, false, |i| {
            ((i * 16) as f64, 1.)
        });
        check(&out, 440.);
    }

    fn tone(n: usize) -> Vec<[f32; 2]> {
        (0..n)
            .map(|i| {
                let x = (TAU * 440.0 * i as f64 / RATE as f64).sin() as f32;
                [x, -0.5 * x]
            })
            .collect()
    }

    fn check(out: &[[f32; 2]], hz: f64) {
        let steady = &out[4096..out.len() - 4096];
        let mut times = Vec::new();
        let mut jump = 0.0_f64;
        for (i, pair) in steady.windows(2).enumerate() {
            let [l, r] = pair[0];
            assert!((l + 2.0 * r).abs() < 1e-5);
            let a = l as f64;
            let b = pair[1][0] as f64;
            jump = jump.max((b - a).abs());
            if a <= 0.0 && b > 0.0 {
                times.push(i as f64 - a / (b - a));
            }
        }
        assert!(times.len() >= 10);
        let measured = RATE as f64 * (times.len() - 1) as f64 / (times.last().unwrap() - times[0]);
        let cents = 1200.0 * (measured / hz).log2();
        eprintln!("{hz} Hz: {measured:.6} Hz, {cents:.4} cents, max step {jump:.6}");
        assert!(cents.abs() < 3.0);
        assert!(jump < 2.1 * (PI * hz / RATE as f64).sin() + 0.001);
        for block in steady.as_chunks::<1024>().0 {
            let rms = (block.iter().map(|p| p[0].powi(2)).sum::<f32>() / 1024.0).sqrt();
            assert!((0.50..0.90).contains(&rms), "RMS {rms}");
        }
    }

    #[test]
    fn octaves() {
        let input = tone(RATE);
        for ratio in [0.5, 2.0, 1.0 / 16.0, 16.0] {
            let mut out = vec![[0.0; 2]; RATE];
            synthesize(&input, &mut out, false, |i| (i as f64, ratio));
            check(&out, 440.0 * ratio);
        }
    }

    #[test]
    fn stretch_and_repeatability() {
        let input = tone(RATE);
        let render = || {
            let mut out = vec![[0.0; 2]; RATE * 3];
            synthesize(&input, &mut out, false, |i| (i as f64 / 3.0, 1.0));
            out
        };
        let out = render();
        assert_eq!(out, render());
        check(&out, 440.0);
    }

    #[test]
    fn reverse_stretch_16_stereo_continuity() {
        // Whole cycles avoid introducing a step at the reversed leading edge.
        let input = tone(RATE / 10);
        let mut out = vec![[0.; 2]; input.len() * 16];
        synthesize(&input, &mut out, true, |i| (i as f64 / 16., 1.));
        for (ch, amplitude) in [1., 0.5].into_iter().enumerate() {
            let limit = amplitude * (2.1 * (PI * 440. / RATE as f64).sin() + 0.001);
            let jump = out
                .windows(2)
                .map(|p| (p[1][ch] - p[0][ch]).abs() as f64)
                .fold(0., f64::max);
            assert!(jump <= limit, "channel {ch}: {jump} > {limit}");
            assert!(
                out[N * 16..N * 17]
                    .iter()
                    .any(|p| p[ch].abs() as f64 > 0.9 * amplitude)
            );
        }
    }

    #[test]
    fn reverse_matches_reversed_input() {
        let mut input = tone(12000);
        let mut a = vec![[0.0; 2]; input.len()];
        let mut b = a.clone();
        synthesize(&input, &mut a, true, |i| (i as f64, 1.0));
        input.reverse();
        synthesize(&input, &mut b, false, |i| (i as f64, 1.0));
        assert_eq!(a, b);
        for (x, y) in a.iter().zip(input) {
            for ch in 0..2 {
                assert!((x[ch] - y[ch]).abs() < 0.001);
            }
        }
    }

    #[test]
    fn silence_tiny_and_extremes() {
        let mut out = vec![[0.0; 2]; 3001];
        synthesize(&[], &mut out, false, |_| unreachable!());
        synthesize(&[[0.0; 2]; 8], &mut out, true, |_| (1.0, 256.0));
        assert!(out.iter().all(|x| *x == [0.0; 2]));
        for ratio in [1.0 / 256.0, 256.0] {
            for n in [1, 17, 3001] {
                out.fill([0.0; 2]);
                synthesize(&[[0.25, -0.5]], &mut out[..n], true, |i| (i as f64, ratio));
                assert!(out.iter().flatten().all(|x| x.is_finite() && x.abs() < 2.0));
            }
        }
    }
}
