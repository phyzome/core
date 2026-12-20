use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase", try_from = "String")]
enum Scale {
    Major,
    Minor,
    Chromatic,
}

impl TryFrom<String> for Scale {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        match name.as_str() {
            "major" => Ok(Self::Major),
            "minor" => Ok(Self::Minor),
            "chromatic" => Ok(Self::Chromatic),
            _ => Err("scale must be major, minor or chromatic"),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snap {
    root: u8,
    scale: Scale,
    #[serde(default = "default_hysteresis")]
    hysteresis_cents: u8,
    #[serde(default = "default_max")]
    max_cents: u8,
    #[serde(default)]
    retune_ms: u16,
    #[serde(default = "full_strength")]
    strength: f64,
    #[serde(default)]
    vibrato: f64,
    #[serde(skip)]
    previous: Option<u8>,
}

fn full_strength() -> f64 {
    1.0
}

fn default_hysteresis() -> u8 {
    10
}

fn default_max() -> u8 {
    120
}

impl Snap {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        // Serde structs also accept positional arrays; only named options are valid.
        if !text.trim_start().starts_with('{') {
            return Err("snap options must be a JSON object".into());
        }
        let options: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if options.root > 11 {
            return Err("root must be in 0..=11".into());
        }
        if options.hysteresis_cents > 49 {
            return Err("hysteresis_cents must be in 0..=49".into());
        }
        if !(1..=150).contains(&options.max_cents) {
            return Err("max_cents must be in 1..=150".into());
        }
        if options.retune_ms > 500 {
            return Err("retune_ms must be in 0..=500".into());
        }
        for (name, value) in [("strength", options.strength), ("vibrato", options.vibrato)] {
            if !(0.0..=1.0).contains(&value) {
                return Err(format!("{name} must be in 0..=1"));
            }
        }
        Ok(options)
    }

    /// Work only on accepted cells. Average within each target for vibrato,
    /// but slew across target boundaries until the next dry gap.
    pub(crate) fn curve(&self, cells: &[Option<(u8, i16)>]) -> Vec<i16> {
        let mut out = vec![0; cells.len()];
        if self.strength == 0.0 {
            return out;
        }
        let mut tail = out.as_mut_slice();
        for run in cells.chunk_by(|a, b| a.is_some() == b.is_some()) {
            let (output, rest) = tail.split_at_mut(run.len());
            tail = rest;
            if run[0].is_none() {
                continue;
            }
            let mut desired = Vec::with_capacity(run.len());
            for note in run.chunk_by(|a, b| a.unwrap().0 == b.unwrap().0) {
                for (i, cell) in note.iter().enumerate() {
                    let raw = f64::from(cell.unwrap().1);
                    let window = &note[i.saturating_sub(10)..(i + 10).min(note.len())];
                    let mean = window.iter().map(|c| f64::from(c.unwrap().1)).sum::<f64>()
                        / window.len() as f64;
                    desired.push(self.strength * (raw + self.vibrato * (mean - raw)));
                }
            }
            for (i, value) in output.iter_mut().enumerate() {
                *value = slew(&desired, i, self.retune_ms).round() as i16;
            }
        }
        out
    }

    fn contains(&self, note: u8) -> bool {
        let degree = (note + 12 - self.root) % 12;
        match self.scale {
            Scale::Major => matches!(degree, 0 | 2 | 4 | 5 | 7 | 9 | 11),
            Scale::Minor => matches!(degree, 0 | 2 | 3 | 5 | 7 | 8 | 10),
            Scale::Chromatic => true,
        }
    }

    pub(crate) fn step(&mut self, midi: Option<f64>, confidence: f64) -> Option<(u8, i16)> {
        // Every dry return breaks continuity, including an excessive correction.
        let previous = self.previous.take();
        let pitch = midi.filter(|p| (0.0..=127.0).contains(p))?;
        if !confidence.is_finite() || confidence < 0.8 {
            return None;
        }

        let lower = (0..=pitch.floor() as u8).rev().find(|&n| self.contains(n));
        let upper = (pitch.ceil() as u8..=127).find(|&n| self.contains(n));
        let target = match (lower, upper) {
            (Some(lo), Some(hi)) => {
                let midpoint = (f64::from(lo) + f64::from(hi)) / 2.0;
                let h = f64::from(self.hysteresis_cents) / 100.0;
                // H < half a semitone, so only a bracketing note can hold.
                match previous {
                    Some(n) if h > 0.0 && n == hi && pitch >= midpoint - h => hi,
                    Some(n) if h > 0.0 && n == lo && pitch <= midpoint + h => lo,
                    _ if pitch <= midpoint => lo,
                    _ => hi,
                }
            }
            (Some(note), None) | (None, Some(note)) => note,
            (None, None) => return None,
        };

        let center = f64::from(target);
        let limit = f64::from(self.max_cents) / 100.0;
        if !(center - limit..=center + limit).contains(&pitch) {
            return None;
        }
        self.previous = Some(target);
        Some((target, ((center - pitch) * 100.0).round() as i16))
    }
}

// Average a causal box filter over each 10 ms output cell. Its step
// response is a linear ramp; integrate exactly even for sub-cell durations.
fn slew(values: &[f64], i: usize, ms: u16) -> f64 {
    if ms == 0 {
        return values[i];
    }
    let duration = f64::from(ms);
    let integral = |t: f64| {
        if t < duration {
            t * t / (2.0 * duration)
        } else {
            t - duration / 2.0
        }
    };
    let mut result = 0.0;
    let mut previous = 0.0;
    for (lag, &value) in values[..=i].iter().rev().enumerate() {
        let t = (lag * 10) as f64;
        let response = (integral(t + 10.0) - integral(t)) / 10.0;
        result += value * (response - previous);
        if response == 1.0 {
            break;
        }
        previous = response;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const C_MAJOR: &str = r#"{"root":0,"scale":"major"}"#;

    #[test]
    fn resolved_options_exclude_history() {
        let mut snap = Snap::parse(C_MAJOR).unwrap();
        let expected = json!({
            "root": 0, "scale": "major", "hysteresis_cents": 10, "max_cents": 120,
            "retune_ms":0,"strength":1.0,"vibrato":0.0
        });
        assert_eq!(serde_json::to_value(&snap).unwrap(), expected);
        assert_eq!(snap.step(Some(60.125), 0.8), Some((60, -13)));
        assert_eq!(serde_json::to_value(&snap).unwrap(), expected);
        assert_eq!(snap.step(Some(61.875), 1.0), Some((62, 13)));
    }

    #[test]
    fn strict_options() {
        for text in [
            r#"[0,"major"]"#,
            r#"{"root":0}"#,
            r#"{"scale":"major"}"#,
            r#"{"root":0.0,"scale":"major"}"#,
            r#"{"root":-1,"scale":"major"}"#,
            r#"{"root":12,"scale":"major"}"#,
            r#"{"root":0,"scale":"Major"}"#,
            r#"{"root":0,"scale":{"major":null}}"#,
            r#"{"root":0,"scale":"minor","previous":60}"#,
            r#"{"root":0,"root":1,"scale":"minor"}"#,
            r#"{"root":0,"scale":"minor","hysteresis_cents":null}"#,
            r#"{"root":0,"scale":"minor","hysteresis_cents":50}"#,
            r#"{"root":0,"scale":"minor","max_cents":null}"#,
            r#"{"root":0,"scale":"minor","max_cents":0}"#,
            r#"{"root":0,"scale":"minor","max_cents":151}"#,
            r#"{"root":0,"scale":"minor","retune_ms":501}"#,
            r#"{"root":0,"scale":"minor","retune_ms":1.2}"#,
            r#"{"root":0,"scale":"minor","strength":-0.1}"#,
            r#"{"root":0,"scale":"minor","strength":1.01}"#,
            r#"{"root":0,"scale":"minor","vibrato":null}"#,
            r#"{"root":0,"scale":"minor","vibrato":2}"#,
        ] {
            assert!(Snap::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn retune_steps_interruptions_and_gaps() {
        let mut snap = Snap::parse(C_MAJOR).unwrap();
        let mut cells = [Some((60, 0)); 50];
        cells[25..].fill(Some((62, 100)));
        assert_eq!(&snap.curve(&cells)[24..27], &[0, 100, 100]);
        snap.retune_ms = 50;
        assert_eq!(&snap.curve(&cells)[24..31], &[0, 10, 30, 50, 70, 90, 100]);
        cells[35..].fill(Some((60, 0)));
        assert_eq!(&snap.curve(&cells)[34..41], &[100, 90, 70, 50, 30, 10, 0]);
        cells[27..35].fill(Some((60, 0)));
        assert_eq!(
            &snap.curve(&cells)[25..33],
            &[10, 30, 40, 40, 40, 30, 10, 0]
        );
        cells[24..29].fill(None);
        cells[29..].fill(Some((62, -100)));
        snap.strength = 0.5;
        assert_eq!(
            &snap.curve(&cells)[24..35],
            &[0, 0, 0, 0, 0, -5, -15, -25, -35, -45, -50]
        );
        snap.retune_ms = 5;
        assert_eq!(&snap.curve(&cells)[29..31], &[-38, -50]);
        snap.strength = 0.0;
        assert_eq!(snap.curve(&cells), [0; 50]);
    }

    #[test]
    fn retune_preserves_five_hz_modulation_without_averaging_across_notes() {
        let mut snap = Snap::parse(C_MAJOR).unwrap();
        let mut cells: Vec<_> = (0..100)
            .map(|i| {
                let cents = (20.0 * (std::f64::consts::TAU * i as f64 / 20.0).sin()).round() as i16;
                Some((60, 40 - cents))
            })
            .collect();
        cells.extend([Some((62, -80)); 20]);
        let hard = snap.curve(&cells);
        assert_eq!((hard[25], hard[35]), (20, 60));
        snap.vibrato = 1.0;
        let preserved = snap.curve(&cells);
        assert_eq!(preserved[10..90], [40; 80]);
        assert_eq!(preserved[100..], [-80; 20]);
    }

    #[test]
    fn boundary_vectors() {
        fn check(h: u8, input: &[i16], targets: &[i16]) {
            let mut snap = Snap::parse(C_MAJOR).unwrap();
            snap.hysteresis_cents = h;
            assert_eq!(input.len(), targets.len());
            for (&cents, &note) in input.iter().zip(targets) {
                let pitch = (cents >= 0).then_some(f64::from(cents) / 100.0);
                let expected = (note >= 0).then_some((note as u8, note * 100 - cents));
                assert_eq!(snap.step(pitch, 1.0), expected, "{cents}");
            }
        }
        check(0, &[6099, 6100, 6101], &[60, 60, 62]);
        check(0, &[6101, 6100, 6099], &[62, 60, 60]);
        check(0, &[6449, 6450, 6451], &[64, 64, 65]);
        check(10, &[6080, 6101, 6109, 6110, 6111], &[60, 60, 60, 60, 62]);
        check(10, &[6120, 6099, 6091, 6090, 6089], &[62, 62, 62, 62, 60]);
        check(
            10,
            &[6120, 6099, -1, 6099, -1, -1, 6100, 6105],
            &[62, 62, -1, 60, -1, -1, 60, 60],
        );
    }

    #[test]
    fn transpose_across_octaves() {
        for root in 0..12 {
            for (scale, targets) in [
                ("major", [0, 0, 2, 2, 4, 5, 5, 7, 7, 9, 9, 11]),
                ("minor", [0, 0, 2, 3, 3, 5, 5, 7, 8, 8, 10, 10]),
                ("chromatic", [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
            ] {
                let options = json!({"root":root, "scale":scale, "hysteresis_cents":0});
                let mut snap = Snap::parse(&options.to_string()).unwrap();
                for (offset, target) in targets.into_iter().enumerate() {
                    let pitch = 60 + root + offset as u8;
                    let note = 60 + root + target;
                    let cents = (i16::from(note) - i16::from(pitch)) * 100;
                    assert_eq!(snap.step(Some(pitch.into()), 1.0), Some((note, cents)));
                }
            }
        }
    }

    #[test]
    fn dry_frames_reset_history() {
        let mut snap = Snap::parse(C_MAJOR).unwrap();
        snap.max_cents = 100;
        for (pitch, confidence) in [
            (None, 1.0),
            (Some(62.0), 0.799),
            (Some(62.0), f64::NAN),
            (Some(f64::NAN), 1.0),
            (Some(-0.01), 1.0),
            (Some(127.01), 1.0),
            (Some(60.999), 1.0),
        ] {
            assert_eq!(snap.step(Some(62.0), 1.0), Some((62, 0)));
            assert_eq!(snap.step(pitch, confidence), None);
            assert_eq!(snap.step(Some(61.0), 0.8), Some((60, -100)));
        }
    }

    #[test]
    fn inclusive_limits() {
        let mut snap =
            Snap::parse(r#"{"root":11,"scale":"major","hysteresis_cents":49,"max_cents":150}"#)
                .unwrap();
        assert_eq!(snap.step(Some(0.0), 1.0), Some((1, 100)));
        assert_eq!(snap.step(Some(2.49), 1.0), Some((1, -149)));
        assert_eq!(snap.step(Some(127.0), 1.0), Some((126, -100)));
        let mut snap = Snap::parse(r#"{"root":0,"scale":"chromatic","max_cents":1}"#).unwrap();
        assert_eq!(snap.step(Some(64.01), 1.0), Some((64, -1)));
        assert_eq!(snap.step(Some(64.011), 1.0), None);
    }
}
