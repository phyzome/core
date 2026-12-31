//! Meter the caller's PCM, not an approximation from the score.
use super::{RATE, bands};
use crate::store;
use serde::Serialize;
use std::{f64::consts::TAU, path::Path};

pub(super) struct Meter {
    bytes: Vec<u8>,
    low: [f64; 2],
    body: [f64; 2],
    bands: bands::Bands,
    /// Band power over every window so far (the score, tail excluded).
    total: [f64; 5],
    frames: usize,
}

#[derive(Serialize)]
pub(super) struct Levels {
    pub rms_dbfs: Option<f64>,
    rms_l_dbfs: Option<f64>,
    rms_r_dbfs: Option<f64>,
    peak_dbfs: Option<f64>,
    balance: Option<f64>,
    correlation: Option<f64>,
    pub fold_power_ratio: Option<f64>,
    low_dbfs: Option<f64>,
    low_side_fraction: Option<f64>,
    high_dbfs: Option<f64>,
    high_to_full_db: Option<f64>,
    /// Level in each of five steep bands (`bands`), in dBFS.
    bands_dbfs: std::collections::BTreeMap<&'static str, Option<f64>>,
}

fn db(power: f64) -> Option<f64> {
    (power > 0.).then(|| 10. * power.log10())
}

fn sample(b: &[u8]) -> f64 {
    f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]])) / 2147483648.
}

impl Meter {
    pub fn open(path: &Path, frames: usize) -> Result<Self, String> {
        // Only the exact 44-byte, single data chunk format emitted by audio::wav.
        let size = 44 + frames * 6;
        let bytes = store::read(path, size)?;
        let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        if bytes.len() != size
            || &bytes[..4] != b"RIFF"
            || word(4) != size - 8
            || &bytes[8..16] != b"WAVEfmt "
            || word(16) != 16
            || bytes[20..24] != [1, 0, 2, 0]
            || word(24) != RATE
            || word(28) != RATE * 6
            || bytes[32..36] != [6, 0, 24, 0]
            || &bytes[36..40] != b"data"
            || word(40) != size - 44
        {
            return Err(format!(
                "expected PHYZOME stereo PCM24 WAV, 48000 Hz, {frames} frames including tail"
            ));
        }
        Ok(Self {
            bytes,
            low: [0.; 2],
            body: [0.; 2],
            bands: bands::Bands::new(),
            total: [0.; 5],
            frames: 0,
        })
    }

    /// BS.1770 integrated loudness and sample peak of the whole file, tail
    /// included.
    pub fn loudness(&self) -> crate::loudness::Reading {
        let frames = self.bytes[44..].as_chunks::<6>().0;
        crate::loudness::measure(frames.iter().map(|f| [sample(f), sample(&f[3..])]))
    }

    // One-pole estimates with continuous state across consecutive windows.
    pub fn window(&mut self, start: usize, end: usize) -> Levels {
        let alpha = |hz: f64| 1. - (-TAU * hz / RATE as f64).exp();
        let (slow, fast) = (alpha(120.), alpha(2000.));
        let (mut ll, mut rr, mut lr, mut mono) = (0., 0., 0., 0.);
        let (mut low, mut low_side, mut high) = (0., 0., 0.);
        let mut peak = 0_f64;
        for frame in self.bytes[44 + start * 6..44 + end * 6].as_chunks::<6>().0 {
            let (l, r) = (sample(frame), sample(&frame[3..]));
            ll += l * l;
            rr += r * r;
            lr += l * r;
            mono += ((l + r) * 0.5).powi(2);
            peak = peak.max(l.abs()).max(r.abs());
            for (i, x) in [l, r].into_iter().enumerate() {
                self.low[i] += slow * (x - self.low[i]);
                self.body[i] += fast * (x - self.body[i]);
                low += self.low[i].powi(2) * 0.5;
                high += (x - self.body[i]).powi(2) * 0.5;
            }
            low_side += ((self.low[0] - self.low[1]) * 0.5).powi(2);
            self.bands.add(l, r);
        }
        let count = (end - start) as f64;
        let band = self.bands.take(end - start);
        for (t, b) in self.total.iter_mut().zip(band) {
            *t += b.map_or(0., |db| 10f64.powf(db / 10.) * count);
        }
        self.frames += end - start;
        let stereo = (ll + rr) * 0.5;
        Levels {
            rms_dbfs: db(stereo / count),
            rms_l_dbfs: db(ll / count),
            rms_r_dbfs: db(rr / count),
            peak_dbfs: db(peak * peak),
            balance: (stereo > 0.).then_some((rr - ll) / (ll + rr)),
            correlation: (ll * rr > 0.).then(|| (lr / (ll * rr).sqrt()).clamp(-1., 1.)),
            fold_power_ratio: (stereo > 0.).then_some(mono / stereo),
            low_dbfs: db(low / count),
            low_side_fraction: (low > 0.).then_some(low_side / low),
            high_dbfs: db(high / count),
            high_to_full_db: if stereo > 0. { db(high / stereo) } else { None },
            // A silent window reads null like every other level here, not
            // the filters' decaying ringing from the window before.
            bands_dbfs: bands::NAMES
                .into_iter()
                .zip(if stereo > 0. { band } else { [None; 5] })
                .collect(),
        }
    }

    /// Band levels over every window measured so far.
    pub fn band_totals(&self) -> std::collections::BTreeMap<&'static str, Option<f64>> {
        bands::NAMES
            .into_iter()
            .zip(self.total.map(|p| db(p / self.frames.max(1) as f64)))
            .collect()
    }
}
