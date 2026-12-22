//! Source bytes are immutable. A clip pins both the original and its 48 kHz
//! stereo conversion so cache hits cannot mask replaced files.
use crate::{probe, resample, store, vocal_pitch::observed_median, wav_in};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

const INPUT_LIMIT: usize = 512 << 20;
/// All of a project's converted recordings, held in memory at once.
pub(crate) const PROJECT_AUDIO: usize = 512 << 20;

pub(crate) fn resolve(file: &Path, project: &mut crate::model::Project) -> Result<(), String> {
    resolve_within(file, project, PROJECT_AUDIO)
}

fn resolve_within(
    file: &Path,
    project: &mut crate::model::Project,
    total: usize,
) -> Result<(), String> {
    use std::{
        collections::{HashMap, HashSet},
        sync::Arc,
    };
    let dir = file.with_extension("audio");
    let mut checked = HashSet::new();
    let mut input_budget = 2_usize << 30;
    let mut loaded = HashMap::new();
    let mut remaining = total;
    for clip in project.layers.iter_mut().flat_map(|l| &mut l.clips) {
        directory(&dir)?;
        if checked.insert((clip.source.clone(), clip.converted.clone())) {
            let binding = dir.join(format!("{}.conversion", clip.source));
            if store::read(&binding, 64)? != clip.converted.as_bytes() {
                return Err(format!("audio conversion mismatch: {}", binding.display()));
            }
            let path = dir.join(format!("{}.wav", clip.source));
            let mut hasher = blake3::Hasher::new();
            let file = store::regular(&path, INPUT_LIMIT.min(input_budget))?;
            let size = file.metadata().map_err(|e| e.to_string())?.len();
            input_budget = input_budget
                .checked_sub(size as usize)
                .ok_or("audio inputs exceed 2 GiB")?;
            hasher
                .update_reader(file.take(size + 1))
                .map_err(|e| e.to_string())?;
            if hasher.finalize().to_hex().as_str() != clip.source {
                return Err(format!("audio file changed: {}", path.display()));
            }
        }
        let path = dir.join(format!("{}.f32", clip.converted));
        if !loaded.contains_key(&clip.converted) {
            let limit = 600 * 48000 * 8;
            let mut file = store::regular(&path, limit)?;
            let size = file.metadata().map_err(|e| e.to_string())?.len() as usize;
            if size > remaining {
                return Err(format!(
                    "the project's recordings are too long together: at most {} MiB once converted to 48 kHz stereo (8 bytes a frame), and {} goes past it; remove the clips of a recording you no longer need, or shorten it outside and import that",
                    total >> 20,
                    path.display()
                ));
            }
            if size > limit || !size.is_multiple_of(8) {
                return Err(format!("audio file changed: {}", path.display()));
            }
            remaining -= size;
            let mut samples = Vec::new();
            samples
                .try_reserve_exact(size / 8)
                .map_err(|_| "cannot allocate converted samples")?;
            let mut hash = blake3::Hasher::new();
            let mut block = [0u8; 65536];
            for offset in (0..size).step_by(block.len()) {
                let n = block.len().min(size - offset);
                file.read_exact(&mut block[..n])
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                hash.update(&block[..n]);
                for pair in block[..n].as_chunks::<8>().0 {
                    let x = [
                        f32::from_le_bytes(pair[..4].try_into().unwrap()),
                        f32::from_le_bytes(pair[4..].try_into().unwrap()),
                    ];
                    if !x.iter().all(|v| v.is_finite() && v.abs() <= 16.) {
                        return Err(format!("invalid audio data: {}", path.display()));
                    }
                    samples.push(x);
                }
            }
            if hash.finalize().to_hex().as_str() != clip.converted
                || file.read(&mut block[..1]).map_err(|e| e.to_string())? != 0
            {
                return Err(format!("audio file changed: {}", path.display()));
            }
            loaded.insert(clip.converted.clone(), Arc::new(samples));
        }
        clip.samples = loaded[&clip.converted].clone();
        if clip.bounds(0.).2 > clip.samples.len() {
            return Err(format!("trim exceeds audio length: {}", path.display()));
        }
    }
    Ok(())
}

fn check_pitch_count(kind: &str, actual: usize, expected: usize) -> Result<(), String> {
    if actual != expected {
        return Err(format!(
            "pitch {kind} count mismatch: expected {expected}, got {actual}"
        ));
    }
    Ok(())
}

pub(crate) fn slices(path: &Path) -> Result<Value, String> {
    let bytes = store::read(path, INPUT_LIMIT)?;
    let wav = wav_in::decode(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let frames = wav.samples.len();
    if wav.rate < 8_000 || frames as u64 > 30 * u64::from(wav.rate) {
        return Err("slices requires at least 8000 Hz and at most 30 seconds".into());
    }
    let source = blake3::hash(&bytes).to_hex().to_string();
    drop(bytes);
    let samples = resample::to_48k(wav.samples, wav.rate)?;
    let mut report = crate::slice_candidates::analyze(&samples);
    report["source"] = json!(source);
    report["frames"] = json!(frames);
    report["sample_rate"] = json!(wav.rate);
    Ok(report)
}

pub(crate) fn pitch(path: &Path, mut snap: Option<crate::snap::Snap>) -> Result<Value, String> {
    let bytes = store::read(path, INPUT_LIMIT)?;
    let wav = wav_in::decode(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let source = blake3::hash(&bytes).to_hex().to_string();
    drop(bytes);
    let frames = wav.samples.len();
    let rate = wav.rate;
    if rate < 8_000 {
        return Err("pitch analysis requires at least 8000 Hz".into());
    }
    // Measure local support before resampling: filter ringing can otherwise
    // make a silent 10 ms gap look voiced. Match the converter's rounding.
    let converted = resample::output_len(frames, rate)?;
    if snap.is_some() && converted > 120 * 48_000 {
        return Err("snap supports up to 120 seconds".into());
    }
    let mut corrections = Vec::new();
    let boundary = |i: usize| {
        if i == converted {
            frames
        } else {
            ((i as u64 * u64::from(rate) + 24_000) / 48_000) as usize
        }
    };
    let supported: Vec<_> = (0..converted)
        .step_by(480)
        .map(|i| {
            let cell = &wav.samples[boundary(i)..boundary((i + 480).min(converted))];
            !cell.is_empty()
                && cell
                    .iter()
                    .map(|[l, r]| ((l + r) * 0.5).powi(2))
                    .sum::<f32>()
                    >= 1e-6 * cell.len() as f32
        })
        .collect();
    let samples = resample::to_48k(wav.samples, rate)?;
    check_pitch_count("resampled frame", samples.len(), converted)?;
    let track = crate::vocal_pitch::analyze(&samples);
    check_pitch_count("observation", track.observations.len(), supported.len())?;
    let span = |a, b, hz: Option<f32>, midi: Option<f32>, confidence: f32| {
        let start = boundary(a);
        let end = boundary(b);
        json!({"start_frame":start,"end_frame":end,
            "start_seconds":start as f64 / f64::from(rate),
            "end_seconds":end as f64 / f64::from(rate),
            "hz":hz,"midi":midi,"key":midi.map(|m| m.round() as u8),
            "cents":midi.map(|m| (m - m.round()) * 100.),"confidence":confidence})
    };
    let mut observations = Vec::with_capacity(track.observations.len());
    let mut notes = Vec::new();
    let mut candidates = track.notes.iter().peekable();
    let mut run = Vec::new();
    let mut sum = 0.0_f64;
    let mut start = 0;
    for (cell, supported) in track.observations.iter().zip(supported) {
        let a = cell.start_frame;
        let b = cell.end_frame;
        // The detector uses context and can bridge brief gaps. Export only
        // supported contiguous spans, never a note over a rejected cell.
        let active = cell.hz.is_some() && supported;
        // A fractional tail hop can round back to the previous endpoint.
        if boundary(a) < boundary(b) {
            let mut row = if active {
                span(a, b, cell.hz, cell.midi, cell.confidence)
            } else {
                span(a, b, None, None, 0.)
            };
            if let Some(rule) = &mut snap {
                corrections.push(snap_row(rule, &mut row));
            }
            observations.push(row);
        } else if snap.is_some() {
            // A rounded-away source tail still occupies a converted cell.
            corrections.push(None);
        }
        let Some(note) = candidates.peek() else {
            continue;
        };
        if a < note.start_frame {
            continue;
        }
        if active {
            if run.is_empty() {
                start = a;
            }
            run.push(cell.midi.unwrap());
            sum += f64::from(cell.confidence);
        }
        if !active || b == note.end_frame {
            if run.len() >= 5 {
                let m = observed_median(&mut run);
                let hz = 440. * 2_f32.powf((m - 69.) / 12.);
                notes.push(span(
                    start,
                    if active { b } else { a },
                    Some(hz.clamp(65., 1100.)),
                    Some(m),
                    (sum / run.len() as f64) as f32,
                ));
            }
            run.clear();
            sum = 0.;
        }
        if b == note.end_frame {
            candidates.next();
        }
    }
    let mut report = json!({"action":"pitch","pitch_version":1,"source":source,
        "frames":frames,"sample_rate":rate,"observations":observations,"notes":notes});
    if let Some(options) = snap {
        report["action"] = json!("snap");
        report["options"] = json!(options);
        report["correction_cents"] = json!(options.curve(&corrections));
    }
    Ok(report)
}

fn snap_row(rule: &mut crate::snap::Snap, row: &mut Value) -> Option<(u8, i16)> {
    let target = rule.step(
        row["midi"].as_f64(),
        row["confidence"].as_f64().unwrap_or_default(),
    );
    row["target_key"] = json!(target.map(|(key, _)| key));
    target
}

#[test]
fn snap_uses_reported_confidence_at_threshold() {
    let mut rule = crate::snap::Snap::parse(r#"{"root":0,"scale":"major"}"#).unwrap();
    for confidence in [0.7996_f32, 0.8_f32.next_down(), 0.8_f32] {
        let mut row = json!({"midi":57.25,"confidence":confidence});
        let shift = snap_row(&mut rule, &mut row);
        let report: Value = serde_json::from_str(&row.to_string()).unwrap();
        let voiced = report["confidence"].as_f64().unwrap() >= 0.8;
        assert_eq!(voiced, confidence >= 0.8);
        assert_eq!(report["target_key"], json!(voiced.then_some(57)));
        assert_eq!(shift, voiced.then_some((57, -25)));
    }
}

pub(crate) fn probe(path: &Path) -> Result<Value, String> {
    let wav = wav_in::decode(&store::read(path, INPUT_LIMIT)?)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let peak = wav
        .samples
        .iter()
        .flatten()
        .fold(0_f32, |p, x| p.max(x.abs()));
    let seconds = wav.samples.len() as f64 / f64::from(wav.rate);
    let samples = resample::to_48k(wav.samples, wav.rate)?;
    let mut info = probe::analyze(&samples, wav.channels);
    info["action"] = json!("probe");
    info["sample_rate"] = json!(wav.rate);
    info["channels"] = json!(wav.channels);
    info["length_seconds"] = json!(seconds);
    info["peak_dbfs"] = json!((peak > 0.).then(|| 20. * f64::from(peak).log10()));
    Ok(info)
}

fn directory(path: &Path) -> Result<(), String> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(format!(
            "expected a real audio directory: {}",
            path.display()
        ));
    }
    Ok(())
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if !store::exists(path)? {
        return store::create(path, bytes);
    }
    if store::read(path, bytes.len())? != bytes {
        return Err(format!("audio file changed: {}", path.display()));
    }
    Ok(())
}

pub(crate) fn import(file: &Path, path: &Path) -> Result<Value, String> {
    let lock = store::Output::lock(file)?;
    store::parse(&store::read(file, store::PROJECT_LIMIT)?)?;
    let bytes = store::read(path, INPUT_LIMIT)?;
    let wav = wav_in::decode(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let source = blake3::hash(&bytes).to_hex().to_string();
    let samples = resample::to_48k(wav.samples, wav.rate)?;
    let frames = samples.len();
    let mut pcm = Vec::new();
    pcm.try_reserve_exact(frames * 8)
        .map_err(|_| "cannot allocate converted PCM")?;
    for x in samples.into_iter().flatten() {
        pcm.extend_from_slice(&x.to_le_bytes());
    }
    let converted = blake3::hash(&pcm).to_hex().to_string();
    let dir = lock.path.with_extension("audio");
    if !store::exists(&dir)? {
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        lock.sync()?;
    }
    directory(&dir)?;
    save(&dir.join(format!("{source}.wav")), &bytes)?;
    save(&dir.join(format!("{converted}.f32")), &pcm)?;
    save(
        &dir.join(format!("{source}.conversion")),
        converted.as_bytes(),
    )?;
    Ok(
        json!({"action":"import","source":source,"converted":converted,
        "frames":frames,"sample_rate":48000,"length_seconds":frames as f64/48000.}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_refuses_short_or_excess_counts() {
        for (kind, expected) in [("resampled frame", 960), ("observation", 2)] {
            assert!(check_pitch_count(kind, expected - 1, expected).is_err());
            assert!(check_pitch_count(kind, expected + 1, expected).is_err());
            assert!(check_pitch_count(kind, expected, expected).is_ok());
        }
    }

    #[test]
    fn bimodal_run_uses_lower_observed_median() {
        let mut run = [72., 60., 72., 60., 72., 60.];
        assert_eq!(observed_median(&mut run), 60.);
    }

    #[test]
    fn recordings_over_the_total_are_named_as_that() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("p");
        let mut score = json!({"version":1,"title":"Tapes","bpm":120,"beats":2,"seed":1,
            "layers":[{"id":"tape","voice":"audio","gain":1,"pan":0,"space":0,"tone":0.5,
                       "mute":false,"notes":[],"automation":[]}]});
        fs::write(&file, score.to_string()).unwrap();
        let mut clips = vec![];
        for (i, frames) in [30_000_u32, 40_000].into_iter().enumerate() {
            let mut wav = b"RIFF".to_vec();
            wav.extend((36 + frames * 4).to_le_bytes());
            wav.extend(b"WAVEfmt ");
            wav.extend(16_u32.to_le_bytes());
            wav.extend([1, 0, 2, 0]);
            wav.extend(48_000_u32.to_le_bytes());
            wav.extend(192_000_u32.to_le_bytes());
            wav.extend([4, 0, 16, 0]);
            wav.extend(b"data");
            wav.extend((frames * 4).to_le_bytes());
            wav.extend((0..frames).flat_map(|n| (n as i16 / 2).to_le_bytes().repeat(2)));
            let path = tmp.path().join(format!("{i}.wav"));
            fs::write(&path, wav).unwrap();
            let got = import(&file, &path).unwrap();
            clips.push(json!({"source":got["source"],"converted":got["converted"],
                "beat":i,"to":0.5}));
        }
        score["layers"][0]["clips"] = json!(clips);
        let load = |total: usize| {
            let mut project = serde_json::from_value(score.clone()).unwrap();
            resolve_within(&file, &mut project, total)
        };
        load(70_000 * 8).unwrap();
        let e = load(70_000 * 8 - 1).unwrap_err();
        assert!(e.contains("recordings are too long together"), "{e}");
        assert!(!e.contains("regular file"), "{e}");
    }
}
