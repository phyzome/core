//! Vocal analysis and edits on disposable synthetic PCM, never recordings.
mod common;
#[path = "common/pitch_cases.rs"]
mod pitch_cases;
#[path = "common/tempo.rs"]
mod tempo;

use serde_json::{Value, json};
use std::{f64::consts::TAU, fs, path::Path};

const RATE: u32 = 44_100;
const PITCH: &[&str] = &["audio", "pitch", "source.wav"];

fn cli(dir: &Path, args: &[&str]) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["ok"], true);
    reply
}

fn header(rate: u32, frames: u32, format: u16, channels: u16, bits: u16) -> Vec<u8> {
    let stride = channels * bits / 8;
    let size = frames * u32::from(stride);
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(format.to_le_bytes());
    bytes.extend(channels.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * u32::from(stride)).to_le_bytes());
    bytes.extend(stride.to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes
}

fn wav(mut sample: impl FnMut(f64) -> f64) -> Vec<u8> {
    let mut bytes = header(RATE, RATE, 1, 1, 16);
    for i in 0..RATE {
        let x = sample(f64::from(i) / f64::from(RATE));
        bytes.extend(((x * 32767.0) as i16).to_le_bytes());
    }
    bytes
}

fn vowel() -> Vec<u8> {
    // A3 + 27 cents. The strongest harmonic is an octave above the pitch;
    // odd partials preserve the fundamental period.
    let hz = 220.0 * 2_f64.powf(27.0 / 1200.0);
    wav(|t| {
        let phase = TAU * hz * t;
        let envelope = (100.0 * (t - 0.2).min(0.8 - t)).clamp(0.0, 1.0);
        envelope
            * (0.09 * phase.sin()
                + 0.46 * (2.0 * phase).sin()
                + 0.22 * (3.0 * phase).sin()
                + 0.12 * (5.0 * phase).sin())
    })
}

fn check_span(row: &Value) -> (f64, f64) {
    let start = row["start_frame"].as_u64().unwrap();
    let end = row["end_frame"].as_u64().unwrap();
    assert!(start < end && end <= u64::from(RATE), "{row}");
    let from = row["start_seconds"].as_f64().unwrap();
    let to = row["end_seconds"].as_f64().unwrap();
    assert!((from * f64::from(RATE) - start as f64).abs() < 0.5);
    assert!((to * f64::from(RATE) - end as f64).abs() < 0.5);
    (from, to)
}

fn check_vowel(row: &Value) {
    let confidence = row["confidence"].as_f64().unwrap();
    assert!(confidence > 0.0 && confidence <= 1.0, "{row}");
    assert_eq!(row["key"].as_u64(), Some(57), "{row}");
    let midi = row["midi"].as_f64().unwrap();
    let cents = row["cents"].as_f64().unwrap();
    let hz = row["hz"].as_f64().unwrap();
    assert!((cents - 27.0).abs() < 8.0, "{row}");
    assert!(((midi - 57.0) * 100.0 - cents).abs() < 0.5, "{row}");
    assert!((1200.0 * (hz / 220.0).log2() - cents).abs() < 0.5, "{row}");
}

#[test]
fn detuned_vowel_tracks_the_fundamental_in_original_frames() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = vowel();
    fs::write(dir.join("source.wav"), &bytes).unwrap();
    let report = cli(dir, PITCH);
    assert_eq!(report, cli(dir, PITCH));
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
    assert_eq!(report["action"], "pitch");
    assert_eq!(report["pitch_version"], 1);
    assert_eq!(report["source"], blake3::hash(&bytes).to_hex().to_string());
    assert_eq!(report["sample_rate"], RATE);
    assert_eq!(report["frames"], RATE);

    let mut next = 0;
    let mut interior = 0;
    for row in report["observations"].as_array().unwrap() {
        let (from, to) = check_span(row);
        assert_eq!(row["start_frame"], next);
        next = row["end_frame"].as_u64().unwrap();
        if from >= 0.3 && to <= 0.7 {
            check_vowel(row);
            interior += 1;
        }
    }
    assert_eq!(next, u64::from(RATE));
    assert!(interior >= 3);
    let notes = report["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let (from, to) = check_span(&notes[0]);
    assert!((from - 0.2).abs() < 0.06 && (to - 0.8).abs() < 0.06);
    check_vowel(&notes[0]);
}

fn check_unvoiced(dir: &Path, bytes: Vec<u8>) {
    fs::write(dir.join("source.wav"), bytes).unwrap();
    let report = cli(dir, PITCH);
    assert_eq!(report["notes"], json!([]));
    let rows = report["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 100);
    for row in rows {
        check_span(row);
        assert_eq!(row["confidence"].as_f64(), Some(0.0), "{row}");
        for field in ["hz", "midi", "key", "cents"] {
            assert_eq!(row.get(field), Some(&Value::Null), "{row}");
        }
    }
}

#[test]
fn silence_and_aperiodic_noise_have_no_guessed_notes() {
    let tmp = tempfile::tempdir().unwrap();
    check_unvoiced(tmp.path(), wav(|_| 0.));
    for initial in [17_u32, 12345, 0xdead_beef] {
        for kind in ["white", "breath", "sibilance", "formant"] {
            eprintln!("{kind}, seed {initial}");
            let mut seed = initial;
            let mut smooth = 0.;
            // Constant-peak band-pass biquad, 800 Hz centre, Q = 4.
            let omega = TAU * 800. / f64::from(RATE);
            let alpha = omega.sin() / 8.;
            let (mut x1, mut x2, mut y1, mut y2) = (0., 0., 0., 0.);
            let bytes = wav(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let x = 0.3 * (f64::from(seed) / f64::from(u32::MAX) - 0.5);
                smooth += 0.25 * (x - smooth);
                match kind {
                    "white" => x,
                    "breath" => smooth,
                    "sibilance" => x - smooth,
                    "formant" => {
                        let y = (alpha * (x - x2) + 2. * omega.cos() * y1 - (1. - alpha) * y2)
                            / (1. + alpha);
                        (x2, x1, y2, y1) = (x1, x, y1, y);
                        y
                    }
                    _ => unreachable!(),
                }
            });
            check_unvoiced(tmp.path(), bytes);
        }
    }
}

#[test]
fn stereo_float_pitch_uses_the_mid_signal_and_source_clock() {
    let tmp = tempfile::tempdir().unwrap();
    for (rate, right) in [(48_000, 0.5), (96_000, 0.5), (48_000, -1.)] {
        let frames = rate / 4;
        let mut bytes = header(rate, frames, 3, 2, 32);
        for i in 0..frames {
            let x = (0.5 * (TAU * 220. * f64::from(i) / f64::from(rate)).sin()) as f32;
            bytes.extend(x.to_le_bytes());
            bytes.extend((right * x).to_le_bytes());
        }
        fs::write(tmp.path().join("source.wav"), bytes).unwrap();
        let report = cli(tmp.path(), PITCH);
        assert_eq!(report["sample_rate"], rate);
        assert_eq!(report["frames"], frames);
        let rows = report["observations"].as_array().unwrap();
        assert_eq!(rows.len(), 25);
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row["start_frame"], i as u32 * (rate / 100));
            assert_eq!(row["end_frame"], (i as u32 + 1) * (rate / 100));
        }
        if right < 0. {
            assert_eq!(report["notes"], json!([]));
            assert!(rows.iter().all(|row| row["hz"].is_null()));
        } else {
            assert_eq!(report["notes"].as_array().unwrap().len(), 1);
            assert_eq!(report["notes"][0]["key"], 57);
        }
    }
}

// Integrate instantaneous frequency so a step never resets oscillator phase.
fn check_legato(dir: &Path, expected: &[i32], mut cents: impl FnMut(f64) -> f64) {
    let mut phase = 0.;
    let bytes = wav(|t| {
        phase += TAU * 220. * (cents(t) / 1200.).exp2() / f64::from(RATE);
        0.5 * phase.sin()
    });
    fs::write(dir.join("source.wav"), bytes).unwrap();
    let report = cli(dir, PITCH);
    let notes = report["notes"].as_array().unwrap();
    let keys: Vec<_> = notes
        .iter()
        .map(|n| n["key"].as_i64().unwrap() as i32)
        .collect();
    assert_eq!(keys, expected, "{notes:?}");
    for (i, note) in notes.iter().enumerate() {
        let (from, to) = check_span(note);
        let middle = (i as f64 + 0.5) / expected.len() as f64;
        assert!(from <= middle && middle < to, "{note}");
    }
}

#[test]
fn legato_steps_with_vibrato_and_portamento_keep_both_keys() {
    let tmp = tempfile::tempdir().unwrap();
    for (depth, hz) in [(30., 5.), (50., 5.5), (100., 6.5)] {
        let vibrato = |t: f64| depth * (TAU * hz * t).sin();
        check_legato(tmp.path(), &[57], vibrato);
        for step in [1, 2, 7] {
            eprintln!("{step} semitones, ±{depth} cents at {hz} Hz");
            check_legato(tmp.path(), &[57, 57 + step], |t| {
                let centre = if t < 0.5 { 0. } else { 100. * f64::from(step) };
                centre + vibrato(t)
            });
        }
    }
    check_legato(tmp.path(), &[57, 59], |t| {
        200. * ((t - 0.46) / 0.08).clamp(0., 1.)
    });
}

#[test]
fn steady_legato_steps_and_fast_run_keep_each_key() {
    let tmp = tempfile::tempdir().unwrap();
    for (step, key) in [(-200., 55), (-100., 56), (90., 58), (100., 58), (200., 59)] {
        eprintln!("{step} cents");
        check_legato(tmp.path(), &[57, key], |t| if t < 0.5 { 0. } else { step });
    }
    let keys = [57, 59, 61, 62, 64, 66, 64, 62, 61, 59];
    check_legato(tmp.path(), &keys, |t| {
        100. * f64::from(keys[(10. * t) as usize] - 57)
    });
}

#[test]
fn perturbed_steps_and_runs_keep_observed_keys() {
    let tmp = tempfile::tempdir().unwrap();
    pitch_cases::perturbed(|expected, audio| {
        let mut bytes = header(48000, audio.len() as u32, 1, 1, 16);
        for [x, _] in audio {
            bytes.extend(((x * 32767.) as i16).to_le_bytes());
        }
        fs::write(tmp.path().join("source.wav"), bytes).unwrap();
        let result = cli(tmp.path(), PITCH);
        let notes = result["notes"].as_array().unwrap();
        let keys: Vec<_> = notes
            .iter()
            .map(|n| n["key"].as_i64().unwrap() as i32)
            .collect();
        assert_eq!(keys, expected, "{notes:?}");
        for (i, note) in notes.iter().enumerate() {
            let mid = (2 * i + 1) * if expected.len() == 2 { 4800 } else { 2400 };
            assert!(note["start_frame"].as_u64().unwrap() <= mid as u64);
            assert!(note["end_frame"].as_u64().unwrap() > mid as u64);
        }
    });
}

#[test]
fn harmonic_with_breath_never_reports_another_pitch() {
    let tmp = tempfile::tempdir().unwrap();
    for snr in [20., 10.] {
        let mut seed = 199_u32;
        let mut breath = 0.;
        // One-pole smoothing reduces uniform noise power by 1/7.
        let gain = (21_f64 * (0.3_f64.powi(2) + 0.15_f64.powi(2) + 0.1_f64.powi(2)) / 2.).sqrt()
            * 10_f64.powf(-snr / 20.);
        let bytes = wav(|t| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            breath += 0.25 * (2. * f64::from(seed) / f64::from(u32::MAX) - 1. - breath);
            let p = TAU * 220. * t;
            0.3 * p.sin() + 0.15 * (2. * p).sin() + 0.1 * (3. * p).sin() + gain * breath
        });
        fs::write(tmp.path().join("source.wav"), bytes).unwrap();
        let result = cli(tmp.path(), PITCH);
        let notes = result["notes"].as_array().unwrap();
        let rows = result["observations"].as_array().unwrap();
        assert!(!notes.is_empty());
        for row in notes
            .iter()
            .chain(rows.iter().filter(|r| !r["hz"].is_null()))
        {
            assert_eq!(row["key"], 57, "{snr}: {row}");
            assert!(row["cents"].as_f64().unwrap().abs() < 20., "{snr}: {row}");
        }
    }
}

#[test]
fn octave_trap_signed_cents_and_glide_accuracy() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("source.wav");
    for (hz, key, amps) in [
        (146.832, 50, [0.08, 1., 0.45, 0.6, 0.25]),
        (446.400, 69, [1., 0.6, 0.3, 0., 0.]),
        (216.845, 57, [1., 0.4, 0.2, 0., 0.]),
        (12000. / 16.5, 78, [1., 0.4, 0.2, 0., 0.]),
        (12000. / 12.5, 83, [1., 0.4, 0.2, 0., 0.]),
    ] {
        let signal = wav(|t| {
            amps.iter()
                .enumerate()
                .map(|(i, amp)| 0.35 * amp * (TAU * hz * t * (i + 1) as f64).sin())
                .sum()
        });
        fs::write(&path, signal).unwrap();
        let result = cli(tmp.path(), PITCH);
        let notes = result["notes"].as_array().unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0]["key"], key);
        let target = 1200. * (hz / 440.).log2() + 100. * f64::from(69 - key);
        let measured = notes[0]["cents"].as_f64().unwrap();
        eprintln!("{hz} Hz: target {target:.3} cents, measured {measured:.3}");
        assert!((measured - target).abs() < 3.);
    }
    let slide = wav(|t| {
        let phase = TAU * 220. * (t.exp2() - 1.) / std::f64::consts::LN_2;
        0.5 * phase.sin() + 0.25 * (2. * phase).sin() + 0.125 * (3. * phase).sin()
    });
    fs::write(path, slide).unwrap();
    let result = cli(tmp.path(), PITCH);
    assert_eq!(result["notes"].as_array().unwrap().len(), 1);
    let mut worst = 0_f64;
    for row in &result["observations"].as_array().unwrap()[5..95] {
        let (a, b) = check_span(row);
        let target = 57. + 6. * (a + b);
        worst = worst.max(100. * (row["midi"].as_f64().unwrap() - target).abs());
    }
    eprintln!("220–440 Hz/s glide, peak interior cell-centre error {worst:.3} cents");
    assert!(worst < 18.);
}

#[test]
fn bounded_notes_do_not_bridge_a_silent_cell_or_overrun_a_partial_tail() {
    let tmp = tempfile::tempdir().unwrap();
    for hz in [65., 220., 1100.] {
        let mut bytes = wav(|t| {
            if (0.5..0.51).contains(&t) {
                0.
            } else {
                0.4 * (TAU * hz * t).sin()
            }
        });
        bytes.truncate(bytes.len() - 22);
        let size = (RATE - 11) * 2;
        bytes[4..8].copy_from_slice(&(size + 36).to_le_bytes());
        bytes[40..44].copy_from_slice(&size.to_le_bytes());
        fs::write(tmp.path().join("source.wav"), bytes).unwrap();
        let report = cli(tmp.path(), PITCH);
        let rows = report["observations"].as_array().unwrap();
        assert_eq!(rows.last().unwrap()["end_frame"], RATE - 11);
        let notes = report["notes"].as_array().unwrap();
        assert!(notes.len() >= 2, "{hz}: {notes:?}");
        for note in notes {
            let (a, b) = check_span(note);
            assert!(a >= 0.51 || b <= 0.5, "{note}");
            assert!((65.0..=1100.0).contains(&note["hz"].as_f64().unwrap()));
        }
        assert_eq!(rows[50]["hz"], Value::Null);
    }
}

#[test]
fn fractional_tail_never_emits_an_empty_observation() {
    let tmp = tempfile::tempdir().unwrap();
    let mut bytes = header(8001, 4801, 1, 1, 16);
    bytes.resize(44 + 4801 * 2, 0);
    fs::write(tmp.path().join("source.wav"), bytes).unwrap();
    let report = cli(tmp.path(), PITCH);
    let rows = report["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 60);
    assert_eq!(rows.last().unwrap()["end_frame"], 4801);

    let mut bytes = header(11025, 5513, 1, 1, 16);
    bytes.resize(44 + 5513 * 2, 0);
    fs::write(tmp.path().join("source.wav"), bytes).unwrap();
    let report = cli(tmp.path(), PITCH);
    let rows = report["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    assert_eq!(rows.last().unwrap()["end_frame"], 5513);
}

#[test]
#[ignore = "explicit ten-minute voiced CLI timing check"]
fn maximum_voiced_duration() {
    let tmp = tempfile::tempdir().unwrap();
    let second = wav(|t| 0.5 * (TAU * 220. * t).sin());
    let mut bytes = header(RATE, RATE * 600, 1, 1, 16);
    for _ in 0..600 {
        bytes.extend_from_slice(&second[44..]);
    }
    fs::write(tmp.path().join("source.wav"), bytes).unwrap();
    let start = std::time::Instant::now();
    let result = cli(tmp.path(), PITCH);
    eprintln!(
        "600 s voiced CLI including JSON decode: {:?}",
        start.elapsed()
    );
    let rows = result["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 60_000);
    assert_eq!(rows.last().unwrap()["end_frame"], RATE * 600);
    assert_eq!(result["notes"].as_array().unwrap().len(), 1);
    assert_eq!(result["notes"][0]["key"], 57);
}

#[test]
fn zero_frame_wav_fails_without_a_partial_report() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("source.wav"), header(RATE, 0, 1, 1, 16)).unwrap();
    let out = common::phyzome(tmp.path()).args(PITCH).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("Empty WAV data"));
}

#[test]
fn below_minimum_rate_fails_without_a_partial_report() {
    let tmp = tempfile::tempdir().unwrap();
    let mut bytes = header(7999, 800, 1, 1, 16);
    bytes.resize(44 + 1600, 0);
    fs::write(tmp.path().join("source.wav"), bytes).unwrap();
    let out = common::phyzome(tmp.path()).args(PITCH).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["ok"], false);
    assert!(error["error"].as_str().unwrap().contains("8000 Hz"));
}

#[test]
fn malformed_wav_fails_without_a_partial_report() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("source.wav");
    let bytes = b"RIFF truncated";
    fs::write(&path, bytes).unwrap();
    let out = common::phyzome(tmp.path()).args(PITCH).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["ok"], false);
    assert!(error["error"].is_string());
    assert_eq!(fs::read(path).unwrap(), bytes.as_slice());
}

#[test]
fn analysis_preserves_import_identity_and_voice_processing_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let project = dir.join("p.json");
    let score = json!({
        "version":1,"title":"Vowel","bpm":120,"beats":2,"seed":17,
        "layers":[{"id":"vox","voice":"audio","gain":1,"pan":0,"space":0,
                   "tone":0.5,"mute":false,"notes":[],"automation":[]}]
    });
    fs::write(&project, score.to_string()).unwrap();
    let bytes = vowel();
    fs::write(dir.join("source.wav"), &bytes).unwrap();
    let imported = cli(dir, &["audio", "import", "p.json", "source.wav"]);
    let add = json!({"op":"clip","layer":"vox","change":{"action":"add","clip":{
        "source":imported["source"],"converted":imported["converted"],"start":0,"to":0.9
    }}});
    cli(dir, &["edit", "p.json", &add.to_string()]);
    let before = fs::read(&project).unwrap();
    let edit = json!({"op":"voice_processing","layer":"vox","settings":{"de_ess_db":-24}});
    cli(dir, &["edit", "p.json", &edit.to_string()]);
    let edited = fs::read(&project).unwrap();
    assert_ne!(before, edited);
    assert_eq!(cli(dir, PITCH)["source"], imported["source"]);
    assert_eq!(fs::read(&project).unwrap(), edited);
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&project).unwrap(), before);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
    let hash = imported["source"].as_str().unwrap();
    assert_eq!(
        fs::read(dir.join(format!("p.audio/{hash}.wav"))).unwrap(),
        bytes
    );
}

const SNAP: &[&str] = &[
    "audio",
    "snap",
    "source.wav",
    r#"{"root":0,"scale":"major"}"#,
];

fn refusal(dir: &Path, args: &[&str]) -> String {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{args:?}");
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["ok"], false);
    error["error"]
        .as_str()
        .expect("error must be a string")
        .to_string()
}

fn refused(dir: &Path, args: &[&str]) {
    drop(refusal(dir, args));
}

#[test]
fn snap_preserves_pitch_and_maps_the_vowel_to_a3_with_dry_silence() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = vowel();
    fs::write(dir.join("source.wav"), &bytes).unwrap();
    let pitch = cli(dir, PITCH);
    let report = cli(dir, SNAP);
    assert_eq!(report["action"], "snap");
    assert_eq!(
        report["options"],
        json!({"root":0,"scale":"major","hysteresis_cents":10,"max_cents":120,
               "retune_ms":0,"strength":1.0,"vibrato":0.0})
    );
    for field in ["source", "sample_rate", "frames", "pitch_version", "notes"] {
        assert_eq!(report[field], pitch[field], "{field}");
    }
    let shifts = report["correction_cents"].as_array().unwrap();
    let rows = report["observations"].as_array().unwrap();
    assert_eq!(shifts.len(), 48_000 / 480);
    assert_eq!(rows.len(), shifts.len());
    assert_eq!(rows[0].get("target_key"), Some(&Value::Null));
    assert_eq!(shifts[0], 0);
    for (i, row) in rows.iter().enumerate() {
        let original = &pitch["observations"][i];
        for (field, value) in original.as_object().unwrap() {
            assert_eq!(row.get(field), Some(value), "{row}");
        }
        let shift = shifts[i].as_i64().unwrap();
        let target = row.get("target_key").unwrap();
        if original["hz"].is_null() || original["confidence"].as_f64().unwrap() < 0.8 {
            assert!(target.is_null(), "{row}");
            assert_eq!(shift, 0);
        } else {
            assert!(target.is_i64(), "{row}");
        }
        if (30..70).contains(&i) {
            check_vowel(row);
            assert_eq!(target.as_i64(), Some(57));
            assert!((-35..=-19).contains(&shift), "{i}: {shift}");
        }
    }
    for options in [
        json!({"root":12,"scale":"major"}),
        json!({"root":-1,"scale":"major"}),
        json!({"root":0,"scale":"unknown"}),
        json!({"root":0,"scale":"major","typo":true}),
        json!({"root":0,"scale":"major","retune_ms":-1}),
        json!({"root":0,"scale":"major","retune_ms":501}),
        json!({"root":0,"scale":"major","retune_ms":1.5}),
        json!({"root":0,"scale":"major","strength":-0.01}),
        json!({"root":0,"scale":"major","strength":1.01}),
        json!({"root":0,"scale":"major","vibrato":-0.01}),
        json!({"root":0,"scale":"major","vibrato":1.01}),
    ] {
        refused(dir, &["audio", "snap", "source.wav", &options.to_string()]);
    }
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

// Adjacent left-channel samples in the renderer's 48 kHz stereo PCM24.
fn peak_step(pcm: &[u8]) -> f64 {
    pcm.windows(9)
        .step_by(6)
        .map(|pair| {
            let sample = |i: usize| {
                i32::from_le_bytes([0, pair[i], pair[i + 1], pair[i + 2]]) as f64 / 2147483648.
            };
            (sample(6) - sample(0)).abs()
        })
        .fold(0_f64, f64::max)
}

#[test]
fn snap_gentle_and_hard_keep_time_and_zero_strength_bypasses_rendering() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Continuous phase across sharp A3 -> flat B3, then an unvoiced hiss.
    let mut phase = 0.;
    let mut seed = 17_u32;
    let bytes = wav(|t| {
        let centre = if t < 0.35 { 32. } else { 168. };
        let cents = centre + 10. * (TAU * 6. * t).sin();
        phase += TAU * 220. * (cents / 1200.).exp2() / f64::from(RATE);
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let hiss = 0.06 * (f64::from(seed) / f64::from(u32::MAX) - 0.5);
        let voiced = (100. * (0.70 - t).max(t - 0.84)).clamp(0., 1.);
        voiced * 0.35 * phase.sin() + (1. - voiced) * hiss
    });
    fs::write(dir.join("source.wav"), &bytes).unwrap();
    let snap = |ms: u32, strength: f64, vibrato: f64| {
        let options = json!({"root":0,"scale":"major","retune_ms":ms,"max_cents":120,"hysteresis_cents":10,
                             "strength":strength,"vibrato":vibrato});
        let report = cli(dir, &["audio", "snap", "source.wav", &options.to_string()]);
        assert_eq!(report["options"], options);
        assert_eq!(report["correction_cents"].as_array().unwrap().len(), 100);
        report
    };
    let hard = snap(0, 1., 0.);
    assert_eq!(hard, cli(dir, SNAP));
    for variant in [snap(60, 1., 0.), snap(0, 1., 1.)] {
        assert_ne!(variant["correction_cents"], hard["correction_cents"]);
    }
    let gentle = snap(60, 0.5, 0.75);
    assert_eq!(gentle, snap(60, 0.5, 0.75));
    let zero = snap(500, 0., 1.);
    assert_eq!(zero["correction_cents"], json!(vec![0; 100]));
    for (range, key, sign) in [(12..30, 57, -1), (48..66, 59, 1)] {
        let mut full = 0;
        let mut soft = 0;
        for i in range {
            assert_eq!(hard["observations"][i]["target_key"], key);
            full += sign * hard["correction_cents"][i].as_i64().unwrap();
            soft += sign * gentle["correction_cents"][i].as_i64().unwrap();
        }
        assert!(full > 18 * 20 && soft > 0 && soft < full, "{full}, {soft}");
    }

    let score = json!({"title":"Legato","bpm":120,"beats":2,
        "layers":[{"id":"vox","voice":"audio"}]});
    cli(dir, &["new", "p.json", &score.to_string()]);
    let imported = cli(dir, &["audio", "import", "p.json", "source.wav"]);
    let add = json!({"op":"clip","layer":"vox","change":{"action":"add","clip":{
        "source":imported["source"],"converted":imported["converted"],"start":0,"to":1
    }}});
    cli(dir, &["edit", "p.json", &add.to_string()]);
    let before = fs::read(dir.join("p.json")).unwrap();
    let render = |name: &str| {
        cli(dir, &["render", "p.json", name]);
        ["mix.wav", "stems/vox.wav"].map(|file| fs::read(dir.join(name).join(file)).unwrap())
    };
    let dry = render("dry");
    for (name, report) in [("zero", zero), ("hard", hard), ("gentle", gentle)] {
        let curve = &report["correction_cents"];
        for i in 74..80 {
            assert_eq!(curve[i], 0);
        }
        let set = json!({"op":"clip","layer":"vox","change":{
            "action":"set","index":0,"correction_cents":curve
        }});
        cli(dir, &["edit", "p.json", &set.to_string()]);
        let out = render(name);
        if name == "zero" {
            assert!(out == dry);
        } else {
            if name == "gentle" {
                assert!(out == render("repeat"));
            }
            for (wet, original) in out.iter().zip(&dry) {
                assert_eq!(wet.len(), original.len());
                assert!(wet != original);
                // Stereo PCM24 at 48 kHz. Compare the same frames, not a
                // re-aligned excerpt: the dry consonant must not move.
                let frame = |cell: usize| 44 + cell * 480 * 6;
                let hiss = frame(74)..frame(80);
                assert!(original[hiss.clone()].iter().any(|&x| x != 0));
                assert!(wet[hiss.clone()] == original[hiss]);
                for boundary in [35, 70, 84] {
                    let window = frame(boundary - 4)..frame(boundary + 4);
                    let baseline = peak_step(&original[window.clone()]);
                    let step = peak_step(&wet[window]);
                    eprintln!("{name} at {boundary}0 ms: peak step {step:.5}, dry {baseline:.5}");
                    assert!(step < 2.5 * baseline);
                }
            }
        }
        cli(dir, &["undo", "p.json"]);
        assert_eq!(fs::read(dir.join("p.json")).unwrap(), before);
    }
}

#[test]
fn snap_resampled_partial_cells_apply_to_the_full_clip() {
    // 4801 samples at 8001 Hz round to 28802 frames, but the boundary
    // at 28800 already maps to source frame 4801. At 8000 Hz one remains.
    for (rate, converted, rows) in [(8001, 28802_usize, 60), (8000, 28806, 61)] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut bytes = header(rate, 4801, 1, 1, 16);
        for i in 0..4801 {
            let phase = TAU * 224. * f64::from(i) / f64::from(rate);
            bytes.extend(((phase.sin() * 16000.) as i16).to_le_bytes());
        }
        fs::write(dir.join("source.wav"), bytes).unwrap();
        let report = cli(dir, SNAP);
        let curve = report["correction_cents"].as_array().unwrap();
        assert_eq!(curve.len(), converted.div_ceil(480));
        assert!(curve[30].as_i64().unwrap() < 0);
        let observations = report["observations"].as_array().unwrap();
        assert_eq!(observations.len(), rows);
        assert_eq!(observations.last().unwrap()["end_frame"], 4801);
        if rate == 8001 {
            assert_eq!(curve[60], 0);
        }
        let score = json!({"title":"Tail","bpm":120,"beats":2,
            "layers":[{"id":"vox","voice":"audio"}]});
        cli(dir, &["new", "p.json", &score.to_string()]);
        let imported = cli(dir, &["audio", "import", "p.json", "source.wav"]);
        let add = json!({"op":"clip","layer":"vox","change":{"action":"add","clip":{
            "source":imported["source"],"converted":imported["converted"],"start":0,
            "to":converted as f64 / 48000.,"correction_cents":curve
        }}});
        cli(dir, &["edit", "p.json", &add.to_string()]);
        cli(dir, &["render", "p.json", "out"]);
        assert!(dir.join("out/stems/vox.wav").is_file());
    }
}

#[test]
fn snap_accepts_120_seconds_and_refuses_one_more_cell_read_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for frames in [5_760_000, 5_760_480] {
        let mut bytes = header(48_000, frames, 1, 1, 16);
        bytes.resize(44 + frames as usize * 2, 0);
        fs::write(dir.join("source.wav"), &bytes).unwrap();
        if frames == 5_760_000 {
            let report = cli(dir, SNAP);
            assert_eq!(report["correction_cents"].as_array().unwrap().len(), 12000);
        } else {
            refused(dir, SNAP);
        }
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        assert!(fs::read(dir.join("source.wav")).unwrap() == bytes);
    }
}

fn inspect_clip_project(dir: &Path) -> Value {
    // Inspect returns the project directly, without the usual `ok` envelope.
    let out = common::phyzome(dir)
        .args(["inspect", "p.json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn harmony_from_a_legacy_score_respects_locks_trim_and_byte_exact_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // The ensemble fixture is byte-identical to the 0.5.1 score.
    common::copy_score(dir, "ensemble", "p.json");
    let path = dir.join("p.json");
    let original = fs::read(&path).unwrap();
    fs::write(dir.join("source.wav"), vowel()).unwrap();
    let src = cli(dir, &["audio", "import", "p.json", "source.wav"]);
    let setup = json!([
        {"op":"add_layer","id":"vox","voice":"audio"},
        {"op":"clip","layer":"vox","change":{"action":"add","clip":{
            "source":src["source"],"converted":src["converted"],
            "start":60013.0/48000.0,"from":0.1,"to":0.9}}}
    ]);
    cli(dir, &["edit", "p.json", &setup.to_string()]);
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"low","root":9,
        "scale":"minor","interval":-3,"min_midi":53,"max_midi":53,"gain":0.2,"pan":-0.4});
    let request = op.to_string();
    for layer in ["bass", "vox"] {
        let lock = json!({"op":"lock","lock":{"id":"keep","kind":"layer","layer":layer}});
        cli(dir, &["edit", "p.json", &lock.to_string()]);
        let locked = fs::read(&path).unwrap();
        refused(dir, &["edit", "p.json", &request]);
        assert_eq!(fs::read(&path).unwrap(), locked);
        cli(dir, &["undo", "p.json"]);
    }
    cli(dir, &["edit", "p.json", &request]);
    let score = inspect_clip_project(dir);
    let part = score["layers"].as_array().unwrap().last().unwrap();
    assert_eq!(part["id"], "low");
    let clip = &part["clips"][0];
    // Detuned A3 (+27 cents) down to F3; placement includes the trim offset.
    assert!((clip["pitch"].as_f64().unwrap() + 4.27).abs() < 0.1);
    let offset = clip["start"].as_f64().unwrap() - clip["from"].as_f64().unwrap();
    assert_eq!((offset * 48000.).round(), 60013. - 4800.);
    cli(dir, &["undo", "p.json"]);
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn harmony_prints_aligned_editable_thirds_with_a_silent_gap_and_guarded_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = wav(|t| {
        let hz = if t < 0.4 { 220. } else { 246.94165 } * 2_f64.powf(0.35 / 12.);
        if (0.4..0.6).contains(&t) {
            return 0.;
        }
        let phase = TAU * hz * t;
        0.32 * phase.sin() + 0.12 * (2. * phase).sin()
    });
    fs::write(dir.join("source.wav"), &bytes).unwrap();
    cli(
        dir,
        &[
            "new",
            "p.json",
            r#"{"title":"Parts","bpm":120,"beats":4,"layers":[{"id":"vox","voice":"audio"}]}"#,
        ],
    );
    let src = cli(dir, &["audio", "import", "p.json", "source.wav"]);
    let snap = cli(dir, SNAP);
    let setup = json!([
        {"op":"clip","layer":"vox","change":{"action":"add","clip":{
            "source":src["source"],"converted":src["converted"],"beat":1,"to":1,
            "correction_cents":snap["correction_cents"],"formant_preservation":0.5}}},
        {"op":"voice_processing","layer":"vox","settings":{"de_ess_db":-24,"ceiling_dbtp":-1}}
    ]);
    cli(dir, &["edit", "p.json", &setup.to_string()]);
    let path = dir.join("p.json");
    let before = fs::read(&path).unwrap();
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":55,"max_midi":76,"gain":0.3,"pan":0.4});
    for (field, value) in [
        ("id", json!("vox")),
        ("scale", json!("chromatic")),
        ("root", json!(12)),
        ("interval", json!(1)),
        ("max_midi", json!(54)),
        ("min_midi", json!(76)),
        ("pan", json!(1.1)),
        ("gain", json!(-0.1)),
        ("index", json!(1)),
    ] {
        let mut bad = op.clone();
        bad[field] = value;
        refused(dir, &["edit", "p.json", &bad.to_string()]);
    }
    refused(dir, &["edit", "p.json", &json!([op, op]).to_string()]);
    let request = op.to_string();
    let preview = cli(dir, &["diff", "p.json", &request]);
    assert_eq!(fs::read(&path).unwrap(), before);
    let hash = preview["revision"].as_str().unwrap();
    let receipt = cli(dir, &["edit", "p.json", &request, "--if-match", hash]);
    assert_eq!(receipt["layers_added"], json!(["high"]));
    assert_eq!(receipt["layers_changed"], json!([]));
    refused(dir, &["undo", "p.json", "--if-match", hash]);
    let project = inspect_clip_project(dir);
    assert_eq!(project["layers"], preview["changes"][0]["after"]);
    let high = &project["layers"][1];
    assert_eq!(high["gain"], 0.3);
    assert_eq!(high["pan"], 0.4);
    let clips = high["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2, "{clips:?}");
    for clip in clips {
        assert_eq!(clip["source"], src["source"]);
        assert_eq!(clip["formant_preservation"], 0.5);
        assert!(clip.get("correction_cents").is_none());
        assert!((clip["pitch"].as_f64().unwrap() - 2.65).abs() < 0.1);
        let offset = clip["start"].as_f64().unwrap() - clip["from"].as_f64().unwrap();
        assert!((offset - 0.5).abs() < 1e-9);
    }
    cli(dir, &["render", "p.json", "print"]);
    let stem = fs::read(dir.join("print/stems/high.wav")).unwrap();
    let mix = fs::read(dir.join("print/mix.wav")).unwrap();
    assert_eq!(stem.len(), mix.len());
    assert!(stem[44 + 43200 * 6..44 + 52800 * 6].iter().all(|&b| b == 0));
    let peak = mix[44..]
        .as_chunks::<3>()
        .0
        .iter()
        .map(|v| i32::from_le_bytes([0, v[0], v[1], v[2]]).unsigned_abs())
        .max()
        .unwrap();
    assert!((100_000_000..1_900_000_000).contains(&peak), "{peak}");
    let pitch = cli(dir, &["audio", "pitch", "print/stems/high.wav"]);
    for (cell, key) in [(70, 60), (130, 62)] {
        assert_eq!(pitch["observations"][cell]["key"], key);
        assert!(pitch["observations"][cell]["cents"].as_f64().unwrap().abs() < 10.);
    }
    cli(
        dir,
        &[
            "edit",
            "p.json",
            r#"{"op":"clip","layer":"high","change":{"action":"set","index":0,"pitch":-4}}"#,
        ],
    );
    cli(dir, &["undo", "p.json"]);
    assert_eq!(inspect_clip_project(dir), project);
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&path).unwrap(), before);
    cli(dir, &["redo", "p.json"]);
    assert_eq!(inspect_clip_project(dir), project);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);

    // Stack identical parts at maximum gain to force common trim.
    for id in ["stack_a", "stack_b"] {
        let mut loud = op.clone();
        loud["id"] = json!(id);
        loud["gain"] = json!(2.);
        cli(dir, &["edit", "p.json", &loud.to_string()]);
    }
    let hot = cli(dir, &["render", "p.json", "hot"]);
    assert!(hot["common_trim_db"].as_f64().unwrap() < 0.);
    let pcm = fs::read(dir.join("hot/mix.wav")).unwrap();
    for v in pcm[44..].as_chunks::<3>().0 {
        let sample = i32::from_le_bytes([0, v[0], v[1], v[2]]);
        assert!(f64::from(sample).abs() <= 0.94 * 2147483648.);
    }
}

#[test]
fn snap_clip_rejects_invalid_edits_renders_in_tune_and_undoes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = vowel();
    fs::write(dir.join("source.wav"), &bytes).unwrap();
    let report = cli(dir, SNAP);
    let score = json!({
        "version":1,"title":"Snap","bpm":120,"beats":4,"seed":17,
        "layers":[{"id":"vox","voice":"audio","gain":1,"pan":0,"space":0,
                   "tone":0.5,"mute":false,"notes":[],"automation":[]}]
    });
    let project = dir.join("p.json");
    fs::write(&project, score.to_string()).unwrap();
    let imported = cli(dir, &["audio", "import", "p.json", "source.wav"]);
    assert_eq!(imported["source"], report["source"]);
    let add = json!({"op":"clip","layer":"vox","change":{"action":"add","clip":{
        "source":imported["source"],"converted":imported["converted"],"start":0,"to":1
    }}});
    cli(dir, &["edit", "p.json", &add.to_string()]);
    let original = inspect_clip_project(dir);
    let before = fs::read(&project).unwrap();
    let shifts = &report["correction_cents"];
    let set = json!({"op":"clip","layer":"vox","change":{
        "action":"set","index":0,"correction_cents":shifts
    }});
    let mut short = set.clone();
    short["change"]["correction_cents"]
        .as_array_mut()
        .unwrap()
        .pop();
    let mut extreme = set.clone();
    extreme["change"]["correction_cents"][50] = json!(9999);
    let mut reversed = set.clone();
    reversed["change"]["reverse"] = json!(true);
    let mut faster = set.clone();
    faster["change"]["speed"] = json!(2);
    for bad in [short, extreme, reversed, faster] {
        refused(dir, &["edit", "p.json", &bad.to_string()]);
        assert_eq!(fs::read(&project).unwrap(), before);
    }
    cli(dir, &["edit", "p.json", &set.to_string()]);
    let corrected = inspect_clip_project(dir);
    assert_eq!(
        &corrected["layers"][0]["clips"][0]["correction_cents"],
        shifts
    );
    for name in ["first", "repeat"] {
        cli(dir, &["render", "p.json", name]);
    }
    let mix = fs::read(dir.join("first/mix.wav")).unwrap();
    assert!(mix == fs::read(dir.join("repeat/mix.wav")).unwrap());
    let stem = fs::read(dir.join("first/stems/vox.wav")).unwrap();
    assert!(stem == fs::read(dir.join("repeat/stems/vox.wav")).unwrap());
    assert_eq!(stem.len(), mix.len());
    let measured = cli(dir, &["audio", "pitch", "first/mix.wav"]);
    let rows = measured["observations"].as_array().unwrap();
    let mut errors: Vec<_> = rows[30..70]
        .iter()
        .filter_map(|row| row["hz"].as_f64())
        .map(|hz| (1200. * (hz / 220.).log2()).abs())
        .collect();
    assert!(errors.len() >= 35, "{errors:?}");
    errors.sort_by(f64::total_cmp);
    eprintln!(
        "snap A3 median absolute error {:.3} cents, {} observations, mix {}, stem {}",
        errors[errors.len() / 2],
        errors.len(),
        blake3::hash(&mix),
        blake3::hash(&stem)
    );
    assert!(errors[errors.len() / 2] < 10., "{errors:?}");
    let ramp = json!([{"at":0,"value":1},{"at":1,"value":1.5}]);
    let changes = [
        json!({"action":"trim","index":0,"from":0.001,"to":1}),
        json!({"action":"trim","index":0,"from":0,"to":0.75}),
        json!({"action":"set","index":0,"reverse":true}),
        json!({"action":"set","index":0,"speed":2}),
        json!({"action":"set","index":0,"pitch":3}),
        json!({"action":"set","index":0,"stretch":1.5}),
        json!({"action":"set","index":0,"speed_curve":ramp}),
        json!({"action":"set","index":0,"pitch_curve":ramp}),
        json!({"action":"set","index":0,"stretch_curve":ramp}),
        json!({"action":"split","index":0,"at":0.5}),
    ];
    let edit = |change: &Value| json!({"op":"clip","layer":"vox","change":change}).to_string();
    let corrected_bytes = fs::read(&project).unwrap();
    for change in &changes {
        refused(dir, &["edit", "p.json", &edit(change)]);
        assert_eq!(fs::read(&project).unwrap(), corrected_bytes, "{change}");
    }

    let clear = json!({"action":"set","index":0,"correction_cents":[]});
    cli(dir, &["edit", "p.json", &edit(&clear)]);
    let cleared = inspect_clip_project(dir);
    assert!(
        cleared["layers"][0]["clips"][0]
            .get("correction_cents")
            .is_none()
    );
    assert_eq!(cleared, original);
    // Replay each edit independently to rule out rejection for invalid input.
    for change in &changes {
        cli(dir, &["edit", "p.json", &edit(change)]);
        assert_ne!(inspect_clip_project(dir), cleared, "{change}");
        cli(dir, &["undo", "p.json"]);
        assert_eq!(inspect_clip_project(dir), cleared, "{change}");
    }
    cli(dir, &["undo", "p.json"]);
    assert_eq!(inspect_clip_project(dir), corrected);
    cli(dir, &["undo", "p.json"]);
    assert_eq!(inspect_clip_project(dir), original);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

fn wav_48k(frames: usize, mut sample: impl FnMut(usize) -> f64) -> Vec<u8> {
    let mut bytes = header(48_000, frames as u32, 1, 1, 16);
    for i in 0..frames {
        bytes.extend(((sample(i) * 32767.0) as i16).to_le_bytes());
    }
    bytes
}

fn tone_48k(frames: usize, hz: f64, amplitude: f64) -> Vec<u8> {
    wav_48k(frames, |i| {
        amplitude * (TAU * hz * i as f64 / 48_000.0).sin()
    })
}

fn new_harmony_project(dir: &Path, bytes: &[u8], beats: u32) -> Value {
    fs::write(dir.join("source.wav"), bytes).unwrap();
    let score = json!({"title":"Harmony","bpm":120,"beats":beats,
        "layers":[{"id":"vox","voice":"audio"}]});
    cli(dir, &["new", "p.json", &score.to_string()]);
    cli(dir, &["audio", "import", "p.json", "source.wav"])
}

#[test]
fn tempo_map_moves_a_corrected_vowel_without_retiming_pitch_cells() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let asset = new_harmony_project(dir, &vowel(), 8);
    let snap = cli(dir, SNAP);
    let cells = &snap["correction_cents"];
    assert!(cells.as_array().unwrap().iter().any(|c| c != 0));
    add_audio_clip(
        dir,
        json!({"source":asset["source"],"converted":asset["converted"],
            "beat":2,"to":1,"correction_cents":cells}),
    );
    tempo::check_clip(dir, 48000, |args| {
        cli(dir, args);
    });
}

fn imported_clip(imported: &Value) -> Value {
    json!({"source": imported["source"], "converted": imported["converted"],
           "start": 0, "to": imported["length_seconds"]})
}

fn add_audio_clip(dir: &Path, clip: Value) {
    let op = json!({"op":"clip","layer":"vox","change":{"action":"add","clip":clip}});
    cli(dir, &["edit", "p.json", &op.to_string()]);
}

fn harmony_clips(project: &Value, id: &str) -> Vec<Value> {
    let layer = project["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("missing harmony layer {id}"));
    layer["clips"].as_array().unwrap().clone()
}

#[test]
fn harmony_connects_legato_octave_drop_targets_in_printed_clips() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // A4 then A3. The upper partials continue through the octave change,
    // becoming the second and fourth harmonics of the lower note.
    let bytes = wav_48k(48_000, |i| {
        let phase = TAU * 220. * i as f64 / 48_000.;
        let upper = 0.3 * (2. * phase).sin() + 0.16 * (4. * phase).sin();
        upper + if i < 24_000 { 0. } else { 0.075 * phase.sin() }
    });
    let imported = new_harmony_project(dir, &bytes, 2);
    add_audio_clip(dir, imported_clip(&imported));
    let source = cli(dir, &["audio", "pitch", "source.wav"]);
    let notes = source["notes"].as_array().unwrap();
    let keys: Vec<_> = notes
        .iter()
        .map(|note| note["key"].as_i64().unwrap())
        .collect();
    assert_eq!(keys, vec![69, 57], "{notes:?}");
    assert_eq!(notes[0]["end_frame"], notes[1]["start_frame"], "{notes:?}");

    let path = dir.join("p.json");
    let before = fs::read(&path).unwrap();
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.4,"pan":0.0});
    cli(dir, &["edit", "p.json", &op.to_string()]);
    let project = inspect_clip_project(dir);
    let clips = harmony_clips(&project, "high");
    assert_eq!(clips.len(), 2, "{clips:?}");
    assert_eq!(clips[0]["to"], clips[1]["from"], "{clips:?}");
    // Connected targets are C5, C5. Without the prior target, A3 would fold
    // to its nominal C4 and shift by about 3 semitones instead of 15.
    for (clip, expected_shift) in clips.iter().zip([3.0, 15.0]) {
        let pitch = clip["pitch"].as_f64().unwrap();
        assert!((pitch - expected_shift).abs() < 0.25, "{clip}");
    }
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

#[test]
fn harmony_keeps_a_voiced_run_ending_in_a_partial_cell() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let frames = 50 * 480 + 440;
    let bytes = tone_48k(frames, 261.6255653, 0.3);
    let imported = new_harmony_project(dir, &bytes, 2);
    add_audio_clip(dir, imported_clip(&imported));
    let path = dir.join("p.json");
    let before = fs::read(&path).unwrap();
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.4,"pan":0.0});
    cli(dir, &["edit", "p.json", &op.to_string()]);
    let project = inspect_clip_project(dir);
    let clips = harmony_clips(&project, "high");
    assert_eq!(clips.len(), 1, "{clips:?}");
    let clip = &clips[0];
    let to = clip["to"].as_f64().unwrap();
    assert_eq!((to * 48000.0).round() as usize, frames, "{clip}");
    assert!(
        (clip["pitch"].as_f64().unwrap() - 4.0).abs() < 0.25,
        "{clip}"
    );
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

#[test]
fn harmony_snap_correction_changes_degree_and_nonzero_trim_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // 10 cents under B-flat 3: raw round is 58 (chromatic in C major), while
    // the snap correction pulls it down to A3 (57).
    let hz = 440.0 * 2_f64.powf((57.9 - 69.0) / 12.0);
    let bytes = tone_48k(48_000, hz, 0.3);
    let imported = new_harmony_project(dir, &bytes, 2);
    let snap = cli(dir, SNAP);
    assert_eq!(snap["source"], imported["source"]);
    let curve = snap["correction_cents"].clone();
    assert_eq!(curve.as_array().unwrap().len(), 100, "{curve}");
    let mut clip = imported_clip(&imported);
    clip["correction_cents"] = curve.clone();
    add_audio_clip(dir, clip);

    let pitch = cli(dir, PITCH);
    let row = &pitch["observations"][50];
    let raw = row["midi"].as_f64().unwrap();
    assert_eq!(raw.round() as i32, 58, "{row}");
    let cell = curve[50].as_i64().unwrap();
    assert!(cell <= -60, "{cell}");
    assert_eq!((raw + cell as f64 / 100.0).round() as i32, 57, "{row}");

    let path = dir.join("p.json");
    let before = fs::read(&path).unwrap();
    // correction_cents requires trim from frame zero; one frame is neither
    // zero nor cell-aligned.
    let trim = json!({"op":"clip","layer":"vox","change":{
        "action":"trim","index":0,"from":1.0 / 48000.0,"to":1.0}});
    let error = refusal(dir, &["edit", "p.json", &trim.to_string()]);
    assert!(error.contains("correction_cents"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), before);

    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.4,"pan":0.0});
    cli(dir, &["edit", "p.json", &op.to_string()]);
    let project = inspect_clip_project(dir);
    let clips = harmony_clips(&project, "high");
    assert_eq!(clips.len(), 1, "{clips:?}");
    let clip = &clips[0];
    assert!(clip.get("correction_cents").is_none(), "{clip}");
    // A3 selects target C4, while the clip keeps the raw ~57.9 center.
    assert!(
        (clip["pitch"].as_f64().unwrap() - 2.1).abs() < 0.25,
        "{clip}"
    );
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

#[test]
fn harmony_refuses_transformed_sources_without_changing_project_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = vowel();
    let imported = new_harmony_project(dir, &bytes, 4);
    add_audio_clip(dir, imported_clip(&imported));
    let path = dir.join("p.json");
    let base = fs::read(&path).unwrap();
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.4,"pan":0.0});
    let request = op.to_string();
    let ramp = json!([{"at":0,"value":1},{"at":1,"value":1.5}]);
    let changes = [
        json!({"action":"set","index":0,"reverse":true}),
        json!({"action":"split","index":0,"at":0.5}),
        json!({"action":"set","index":0,"speed":2}),
        json!({"action":"set","index":0,"stretch":1.5}),
        json!({"action":"set","index":0,"pitch":3}),
        json!({"action":"set","index":0,"speed_curve":ramp}),
        json!({"action":"set","index":0,"pitch_curve":ramp}),
        json!({"action":"set","index":0,"stretch_curve":ramp}),
    ];
    for change in &changes {
        let edit = json!({"op":"clip","layer":"vox","change":change}).to_string();
        cli(dir, &["edit", "p.json", &edit]);
        let changed = fs::read(&path).unwrap();
        assert_ne!(changed, base, "{change}");
        let error = refusal(dir, &["edit", "p.json", &request]);
        assert!(error.contains("harmony requires"), "{change}: {error}");
        assert_eq!(fs::read(&path).unwrap(), changed, "{change}");
        cli(dir, &["undo", "p.json"]);
        assert_eq!(fs::read(&path).unwrap(), base, "{change}");
    }
    // The untouched source is accepted, so these refusals are the transforms.
    cli(dir, &["edit", "p.json", &request]);
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&path).unwrap(), base);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

#[test]
fn harmony_refuses_silent_voice_without_changing_project_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = wav_48k(48_000, |_| 0.0);
    let imported = new_harmony_project(dir, &bytes, 2);
    add_audio_clip(dir, imported_clip(&imported));
    let path = dir.join("p.json");
    let before = fs::read(&path).unwrap();
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.4,"pan":0.0});
    let error = refusal(dir, &["edit", "p.json", &op.to_string()]);
    assert!(error.contains("no supported diatonic notes"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

#[test]
fn harmony_refuses_shifts_beyond_48_semitones_with_pitch_error() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = tone_48k(48_000, 261.6255653, 0.3);
    let imported = new_harmony_project(dir, &bytes, 2);
    add_audio_clip(dir, imported_clip(&imported));
    let path = dir.join("p.json");
    let before = fs::read(&path).unwrap();
    // +52 semitones (C4 to a far-up E) and -60 semitones (two octaves up
    // folded into a low range) both land outside clip pitch's -48..=48.
    for (interval, min_midi, max_midi) in [(3, 110, 127), (15, 0, 11)] {
        let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
            "scale":"major","interval":interval,"min_midi":min_midi,"max_midi":max_midi,
            "gain":0.4,"pan":0.0});
        let error = refusal(dir, &["edit", "p.json", &op.to_string()]);
        assert!(error.contains("shift exceeds 48 semitones"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

#[test]
fn harmony_refuses_every_lock_kind_without_changing_project_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = vowel();
    let imported = new_harmony_project(dir, &bytes, 4);
    add_audio_clip(dir, imported_clip(&imported));
    let path = dir.join("p.json");
    let base = fs::read(&path).unwrap();
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.4,"pan":0.0});
    let request = op.to_string();
    let locks = [
        json!({"id":"keep_layer","kind":"layer","layer":"vox"}),
        json!({"id":"keep_notes","kind":"notes","layer":"vox"}),
        json!({"id":"keep_harmony","kind":"harmony","layer":"vox","start":0,"end":2}),
        json!({"id":"keep_time","kind":"time","start":0,"end":2}),
    ];
    for lock in locks {
        let id = lock["id"].as_str().unwrap().to_string();
        let edit = json!({"op":"lock","lock":lock}).to_string();
        cli(dir, &["edit", "p.json", &edit]);
        let locked = fs::read(&path).unwrap();
        assert_ne!(locked, base, "{id}");
        let error = refusal(dir, &["edit", "p.json", &request]);
        assert!(
            error.contains(id.as_str()) && error.contains("lock"),
            "{id}: {error}"
        );
        assert_eq!(fs::read(&path).unwrap(), locked, "{id}");
        cli(dir, &["undo", "p.json"]);
        assert_eq!(fs::read(&path).unwrap(), base, "{id}");
    }
    cli(dir, &["edit", "p.json", &request]);
    cli(dir, &["undo", "p.json"]);
    assert_eq!(fs::read(&path).unwrap(), base);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}

#[test]
fn harmony_refuses_more_than_256_clips_without_changing_project_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // 260 runs of five voiced cells separated by one sub-gate cell. The
    // detector stays on one continuous C5; only the per-cell energy gate
    // splits the adapter into runs, leaving a margin over 257 spans.
    let runs = 260;
    let frames = runs * 6 * 480;
    let hz = 523.2511306011972;
    let bytes = wav_48k(frames, |i| {
        let amplitude = if (i / 480) % 6 == 5 { 0.0002 } else { 0.3 };
        amplitude * (TAU * hz * i as f64 / 48_000.0).sin()
    });
    let imported = new_harmony_project(dir, &bytes, 32);
    assert_eq!(imported["frames"].as_u64(), Some(frames as u64));
    add_audio_clip(dir, imported_clip(&imported));
    let path = dir.join("p.json");
    let before = fs::read(&path).unwrap();
    let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
        "scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.4,"pan":0.0});
    let error = refusal(dir, &["edit", "p.json", &op.to_string()]);
    assert!(error.contains("256"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
}
