//! Offline, zero-delay stereo conversion. All times are relative to frame zero.

use std::f64::consts::PI;

const OUT: u64 = 48_000;
const RADIUS: usize = 48;
const GRID: usize = 1024;

pub(crate) fn output_len(frames: usize, rate: u32) -> Result<usize, String> {
    let rate = u64::from(rate);
    if rate == 0 {
        return Err("sample rate must be positive".into());
    }
    if frames as u64 > 600 * rate {
        return Err("audio exceeds 600 seconds".into());
    }
    // Round to nearest, retaining at least one frame for nonempty clips.
    let n = (frames as u64 * OUT + rate / 2) / rate;
    Ok(n.max(u64::from(frames != 0)) as usize)
}

// Distance in frames at the *lower* rate. The Blackman window and 7%
// transition margin place the stop band at the lower Nyquist frequency.
fn kernel(x: f64) -> f64 {
    if x == 0.0 {
        return 0.93;
    }
    if x >= RADIUS as f64 {
        return 0.0;
    }
    let a = PI * x;
    let b = a / RADIUS as f64;
    (0.93 * a).sin() / a * (0.42 + 0.5 * b.cos() + 0.08 * (2.0 * b).cos())
}

pub(crate) fn to_48k(samples: Vec<[f32; 2]>, rate: u32) -> Result<Vec<[f32; 2]>, String> {
    let count = output_len(samples.len(), rate)?;
    if rate == OUT as u32 || count == 0 {
        return Ok(samples);
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(count)
        .map_err(|_| "cannot allocate 48 kHz audio")?;
    let rate = u64::from(rate);
    let scale = OUT as f64 / rate.max(OUT) as f64;
    let radius = (RADIUS as f64 / scale).ceil() as usize;
    let width = 2 * radius;

    // Cache one repeating cycle for common ratios. For long cycles or
    // extreme decimation, interpolate a fixed half-kernel instead. Neither
    // table grows without bound, and total taps are O(input + output).
    let mut a = OUT;
    let mut b = rate;
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let period = (OUT / a) as usize;
    let cache = period <= 128_000 / width && period <= count;
    let table: Vec<f64> = if cache {
        (0..period)
            .flat_map(|phase| {
                let frac = (phase as u64 * rate % OUT) as f64 / OUT as f64;
                (0..width)
                    .map(move |tap| kernel(((tap + 1) as f64 - radius as f64 - frac).abs() * scale))
            })
            .collect()
    } else {
        (0..=RADIUS * GRID + 1)
            .map(|i| kernel(i as f64 / GRID as f64))
            .collect()
    };

    for i in 0..count {
        // Integer clock: no accumulation of fractional timing error.
        let time = i as u64 * rate;
        let center = (time / OUT) as usize;
        let start = (center + 1).saturating_sub(radius);
        let end = (center + radius + 1).min(samples.len());
        let input = &samples[start..end];
        let mut sum = [0.0_f64; 2];
        let mut gain = 0.0;
        let mut add = |frame: &[f32; 2], w: f64| {
            sum[0] += f64::from(frame[0]) * w;
            sum[1] += f64::from(frame[1]) * w;
            gain += w;
        };
        if cache {
            let offset = (i % period) * width + (start + radius - (center + 1));
            for (frame, &w) in input.iter().zip(&table[offset..offset + input.len()]) {
                add(frame, w);
            }
        } else {
            let frac = (time % OUT) as f64 / OUT as f64;
            let origin = (center - start) as f64 + frac;
            for (j, frame) in input.iter().enumerate() {
                let x = ((j as f64 - origin).abs() * scale).min(RADIUS as f64) * GRID as f64;
                let k = x as usize;
                add(frame, table[k] + (x - k as f64) * (table[k + 1] - table[k]));
            }
        }
        // Normalize just the available taps, preserving DC even at clip edges.
        output.push([(sum[0] / gain) as f32, (sum[1] / gain) as f32]);
    }
    Ok(output)
}

/// Reads a recording faster than it was made. What would land above 24 kHz is
/// taken out first; reading between two frames alone would fold it back down.
pub(crate) struct Tape {
    scale: f64,
    radius: usize,
}

/// Half the kernel, `GRID` steps to a frame.
static TABLE: std::sync::LazyLock<Vec<f64>> = std::sync::LazyLock::new(|| {
    (0..=RADIUS * GRID + 1)
        .map(|i| kernel(i as f64 / GRID as f64))
        .collect()
});

impl Tape {
    pub(crate) fn new(speed: f64) -> Self {
        Self {
            scale: 1. / speed,
            radius: (RADIUS as f64 * speed).ceil() as usize,
        }
    }

    /// The sound `fraction` of a frame past `frame`, in playing direction. It
    /// looks past the edges of a clip, so that a split one prints as before.
    pub(crate) fn at(
        &self,
        samples: &[[f32; 2]],
        frame: usize,
        fraction: f64,
        reverse: bool,
    ) -> [f32; 2] {
        let table = &**TABLE;
        let last = samples.len() - 1;
        // As many frames as there are on either side, in playing direction.
        let (behind, ahead) = if reverse {
            (last - frame, frame)
        } else {
            (frame, last - frame)
        };
        let behind = behind.min(self.radius - 1);
        let ahead = ahead.min(self.radius);
        let first = if reverse {
            frame + behind
        } else {
            frame - behind
        };
        let mut sum = [0f64; 2];
        let mut gain = 0.;
        for i in 0..=behind + ahead {
            let x = (i as f64 - behind as f64 - fraction).abs() * self.scale;
            let x = x.min(RADIUS as f64) * GRID as f64;
            let k = x as usize;
            let w = table[k] + (x - k as f64) * (table[k + 1] - table[k]);
            let from = samples[if reverse { first - i } else { first + i }];
            sum[0] += f64::from(from[0]) * w;
            sum[1] += f64::from(from[1]) * w;
            gain += w;
        }
        // Only the frames there are, so a steady level stays at the very edge.
        sum.map(|x| (x / gain) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn lengths_and_limits() {
        assert!(to_48k(vec![], 0).is_err());
        assert!(to_48k(vec![], 44_100).unwrap().is_empty());
        assert!(to_48k(vec![[0.0; 2]; 601], 1).is_err());
        for rate in [1, 44_101, 48_000, 192_000] {
            let n = 600 * rate as usize;
            assert_eq!(output_len(n, rate).unwrap(), 28_800_000);
            assert!(output_len(n + 1, rate).is_err());
        }
        assert_eq!(to_48k(vec![[0.0; 2]; 441], 44_100).unwrap().len(), 480);
        assert_eq!(to_48k(vec![[0.0; 2]; 5], 96_000).unwrap().len(), 3);
    }

    #[test]
    fn bypass_and_edges() {
        let frame = [-0.0, f32::from_bits(0x7fc00001)];
        let result = to_48k(vec![frame], 48_000).unwrap();
        assert_eq!(result[0].map(f32::to_bits), frame.map(f32::to_bits));
        for (rate, n) in [(1, 1), (44_100, 441), (96_001, 31), (u32::MAX, 1)] {
            let dc = [0.25, -0.75];
            let out = to_48k(vec![dc; n], rate).unwrap();
            assert!(!out.is_empty() && out.iter().all(|&s| s == dc));
        }
    }

    #[test]
    fn repeatable_passband_sweep() {
        // Linear chirp, 100 Hz to 18 kHz over 100 ms.
        let wave = |t: f64| (TAU * (100.0 * t + 89_500.0 * t * t)).sin() as f32;
        for rate in [44_100, 44_101, 96_000] {
            let input: Vec<_> = (0..rate / 10)
                .map(|i| [wave(i as f64 / rate as f64), 0.0])
                .collect();
            let out = to_48k(input.clone(), rate).unwrap();
            assert_eq!(out, to_48k(input, rate).unwrap());
            assert_eq!(out.len(), 4800);
            // The index is also the time of the expected sample.
            #[allow(clippy::needless_range_loop)]
            for i in 64..out.len() - 64 {
                assert_eq!(out[i][1], 0.0);
                assert!((out[i][0] - wave(i as f64 / 48_000.0)).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn rejects_foldback() {
        for rate in [96_000, 96_001, 192_000] {
            let input = (0..rate / 20)
                .map(|i| {
                    let phase = TAU * i as f64 / rate as f64;
                    [
                        (24_500.0 * phase).sin() as f32,
                        (37_000.0 * phase).cos() as f32,
                    ]
                })
                .collect();
            let out = to_48k(input, rate).unwrap();
            let peak = out[64..out.len() - 64]
                .iter()
                .flatten()
                .fold(0.0_f32, |p, v| p.max(v.abs()));
            assert!(peak < 0.0002, "{rate}: {peak}");
        }
    }
}
