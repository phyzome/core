#[path = "slices/analysis.rs"]
mod analysis;
mod common;
#[path = "common/tempo.rs"]
mod tempo;
use serde_json::{Value, json};
use std::{f64::consts::TAU, fs, path::Path};

const RATE: u32 = 44_100;
const CLOCK: f64 = 48_000.;
const ANALYSIS: u64 = 72_000;

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let expected = if ok { 0 } else { 1 };
    assert_eq!(out.status.code(), Some(expected), "{args:?}: {err}");
    assert!(if ok {
        out.stderr.is_empty()
    } else {
        out.stdout.is_empty()
    });
    let value: Value = serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap();
    assert!(value["ok"] == ok && (ok || value["error"].is_string()));
    value
}

fn write_wav(dir: &Path, name: &str, samples: &[i16]) -> Vec<u8> {
    let wav = wav_bytes(RATE, 1, 16, false, &pcm16(samples));
    fs::write(dir.join(name), &wav).unwrap();
    wav
}

fn wav_bytes(rate: u32, channels: u16, bits: u16, float: bool, data: &[u8]) -> Vec<u8> {
    let tag: u16 = if float { 3 } else { 1 };
    let align = channels * (bits / 8);
    let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
    wav.extend(tag.to_le_bytes());
    wav.extend(channels.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * u32::from(align)).to_le_bytes());
    wav.extend(align.to_le_bytes());
    wav.extend(bits.to_le_bytes());
    wav.extend(b"data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    if !data.len().is_multiple_of(2) {
        wav.push(0);
    }
    let size = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&size.to_le_bytes());
    wav
}

fn pcm16(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

// 200 Hz: silence, 30 ms faded hit falling to 0.45 sustain, 60 ms release.
fn pitched() -> Vec<i16> {
    (0..66_150)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            let env = ((t - 0.20) / 0.03).clamp(0., 1.) * ((1.20 - t) / 0.06).clamp(0., 1.);
            let body = 0.45 + 0.25 * (-(t - 0.23).max(0.) / 0.09).exp();
            (env * body * (TAU * 200. * t).sin() * 32_767.).round() as i16
        })
        .collect()
}

fn span(row: &Value, limit: u64) -> (u64, u64) {
    let start = row["start_frame"].as_u64().unwrap();
    let end = row["end_frame"].as_u64().unwrap();
    let confidence = row["confidence"].as_f64().unwrap();
    assert!(start < end && end <= limit && confidence > 0. && confidence <= 1.);
    (start, end)
}

fn regions(report: &Value, key: &str) -> Vec<(u64, u64)> {
    let rows = report[key].as_array().unwrap();
    for pair in rows.windows(2) {
        assert!(pair[0]["confidence"].as_f64().unwrap() >= pair[1]["confidence"].as_f64().unwrap());
    }
    rows.iter().map(|row| span(row, ANALYSIS)).collect()
}

fn check(report: &Value) {
    assert_eq!(report["action"], "slices");
    assert_eq!(report["frames"], 66_150);
    assert_eq!(report["sample_rate"], RATE);
    assert_eq!(report["analysis_rate"], 48_000);
    assert_eq!(report["analysis_frames"], ANALYSIS);
    let mut hit = false;
    for r in report["transients"].as_array().unwrap() {
        let f = r["frame"].as_f64().unwrap();
        let c = r["confidence"].as_f64().unwrap();
        assert!(f >= 0. && f < ANALYSIS as f64 && (0. ..=1.).contains(&c));
        hit |= (f / CLOCK - 0.20).abs() <= 0.06;
    }
    assert!(hit);
    let mut pitched = 0;
    for row in report["tone"].as_array().unwrap() {
        let (s, e) = span(row, ANALYSIS);
        let hz = row["hz"].as_f64().unwrap();
        pitched += if (hz - 200.).abs() <= 8. { e - s } else { 0 };
    }
    assert!(pitched >= 12_000);
    let cuts = regions(report, "cuts");
    let audible = |&(s, e): &(u64, u64)| e.min(57_600).saturating_sub(s.max(9_600));
    assert!(cuts.iter().any(|c| audible(c) >= 4_800));
    let loops = regions(report, "loops");
    let inside = |&(s, e): &(u64, u64)| s >= 9_600 && e <= 57_600 && e - s >= 4_800;
    assert!(!loops.is_empty() && loops.iter().all(inside));
}

#[test]
fn tempo_map_moves_a_suggested_cut_without_retiming_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write_wav(dir, "source.wav", &pitched());
    let report = cli(dir, &["audio", "slices", "source.wav"], true);
    let cut = &report["cuts"][0];
    let (start, end) = span(cut, ANALYSIS);
    let score = json!({"title":"Cut","bpm":120,"beats":8,
        "layers":[{"id":"tape","voice":"audio"}]});
    cli(dir, &["new", "p.json", &score.to_string()], true);
    let asset = cli(dir, &["audio", "import", "p.json", "source.wav"], true);
    let op = json!({"op":"clip","layer":"tape","change":{"action":"add","clip":{
        "source":asset["source"],"converted":asset["converted"],"beat":2,
        "from":cut["start_seconds"],"to":cut["end_seconds"]}}});
    cli(dir, &["edit", "p.json", &op.to_string()], true);
    tempo::check_clip(dir, (end - start) as usize, |args| {
        cli(dir, args, true);
    });
}

#[test]
fn pitched_hit_is_read_only_deterministic_and_its_cut_trims_with_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = write_wav(dir, "source.wav", &pitched());
    let report = cli(dir, &["audio", "slices", "source.wav"], true);
    assert_eq!(report, cli(dir, &["audio", "slices", "source.wav"], true));
    check(&report);
    assert_eq!(fs::read(dir.join("source.wav")).unwrap(), bytes);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    let score = json!({"title":"S","bpm":120,"beats":4,"seed":3,
        "layers":[{"id":"tape","voice":"audio"}]});
    cli(dir, &["new", "p", &score.to_string()], true);
    let asset = cli(dir, &["audio", "import", "p", "source.wav"], true);
    assert_eq!(asset["frames"], ANALYSIS);
    assert_eq!(asset["source"], report["source"]);
    let hash = asset["converted"].as_str().unwrap();
    let pcm = fs::read(dir.join(format!("p.audio/{hash}.f32"))).unwrap();
    let sample = |frame: u64| {
        let i = frame as usize * 8;
        f32::from_le_bytes(pcm[i..i + 4].try_into().unwrap())
    };
    for (a, b) in regions(&report, "loops") {
        let jump = sample(a) - sample(b - 1);
        assert!(jump.abs() < 0.025);
        assert!((jump - (sample(b - 1) - sample(b - 2))).abs() < 0.005);
    }
    let clip = json!({"source":asset["source"],"converted":asset["converted"],"start":0,"to":1.5});
    let add = json!([{"op":"clip","layer":"tape","change":{"action":"add","clip":clip}}]);
    cli(dir, &["edit", "p", &add.to_string()], true);
    let original = fs::read(dir.join("p")).unwrap();
    let cuts = regions(&report, "cuts");
    let &(start, end) = cuts.iter().max_by_key(|&&(s, e)| e - s).unwrap();
    let trim = json!([{"op":"clip","layer":"tape","change":{"action":"trim","index":0,
        "from":start as f64 / CLOCK,"to":end as f64 / CLOCK}}]);
    cli(dir, &["edit", "p", &trim.to_string()], true);
    let edited: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    let clip = &edited["layers"][0]["clips"][0];
    let edge = |k: &str| (clip[k].as_f64().unwrap() * CLOCK).round() as u64;
    assert_eq!((edge("from"), edge("to")), (start, end));
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);

    // Manual trim accepts explicit frames, not just a suggestion index.
    let manual = (12347_u64, 45119_u64);
    assert!(!cuts.contains(&manual));
    let trim = json!([{"op":"clip","layer":"tape","change":{"action":"trim","index":0,
        "from":manual.0 as f64 / CLOCK,"to":manual.1 as f64 / CLOCK}}]);
    cli(dir, &["edit", "p", &trim.to_string()], true);
    let edited: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    let clip = &edited["layers"][0]["clips"][0];
    for (key, frame) in [("from", manual.0), ("to", manual.1)] {
        assert_eq!((clip[key].as_f64().unwrap() * CLOCK).round() as u64, frame);
    }
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

fn assets(dir: &Path) -> std::collections::BTreeMap<std::ffi::OsString, Vec<u8>> {
    fs::read_dir(dir.join("p.audio"))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name(), fs::read(entry.path()).unwrap())
        })
        .collect()
}

#[test]
fn vocal_cuts_make_ten_second_groove_and_fades_reduce_exposed_edges() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Two harmonic vowels. A sub-floor pedestal of 3 LSB (about -81 dBFS)
    // exposes the second vowel's cut against silence, even at the quietest
    // crossing.
    const PEDESTAL: i16 = 3;
    let mut x = vec![0i16; 48000];
    x[24000..].fill(PEDESTAL);
    for (start, period) in [(4800, 240), (28800, 160)] {
        for (i, s) in x[start..start + 14400].iter_mut().enumerate() {
            let phase = TAU * i as f64 / period as f64;
            *s += (8500. * (phase.cos() + 0.4 * (2. * phase).cos() + 0.3 * (3. * phase).cos()))
                as i16;
        }
    }
    let wav = wav_bytes(48000, 1, 16, false, &pcm16(&x));
    fs::write(dir.join("voice.wav"), &wav).unwrap();
    let report = cli(dir, &["audio", "slices", "voice.wav"], true);
    let cuts = report["cuts"].as_array().unwrap();
    assert_eq!(cuts.len(), 2, "{report}");
    let onsets = [4800_u64, 28800];
    for (cut, onset) in cuts.iter().zip(onsets) {
        let (a, b) = span(cut, 48000);
        assert!(a <= onset && onset - a <= 96 && b.abs_diff(onset + 14400) <= 96);
        let endpoints = (x[a as usize], x[b as usize - 1]);
        let bed = if onset == 4800 { 0 } else { PEDESTAL };
        assert_eq!(endpoints, (bed, bed));
        let expected = u64::from(bed != 0);
        assert_eq!(cut["fade_in_frames"], expected);
        assert_eq!(cut["fade_out_frames"], expected);
    }
    let score = json!({"title":"Vowels","bpm":120,"beats":20,"seed":3,
        "layers":[{"id":"vox","voice":"audio"}]});
    cli(dir, &["new", "p", &score.to_string()], true);
    let project = || fs::read(dir.join("p")).unwrap();
    let original = project();
    let asset = cli(dir, &["audio", "import", "p", "voice.wav"], true);
    let staged = assets(dir);
    assert!(!staged.is_empty());
    let edit = |changes: Vec<Value>| {
        let batch: Vec<_> = changes
            .into_iter()
            .map(|change| json!({"op":"clip","layer":"vox","change":change}))
            .collect();
        cli(dir, &["edit", "p", &json!(batch).to_string()], true);
    };
    edit((0..20).map(|i| {
        let cut = &cuts[i%2];
        json!({"action":"add","clip":{"source":asset["source"],"converted":asset["converted"],
            "start":i as f64/2.,"from":cut["start_seconds"],"to":cut["end_seconds"]}})
    }).collect());
    let unfaded = project();
    assert_ne!(unfaded, original);
    let render = |name: &str| {
        cli(dir, &["render", "p", name], true);
        let mix = fs::read(dir.join(name).join("mix.wav")).unwrap();
        assert_eq!(mix.len(), 44 + 480000 * 6);
        let stem = fs::read(dir.join(name).join("stems/vox.wav")).unwrap();
        assert_eq!(mix, stem);
        mix
    };
    let before = render("raw");
    let fade = |cut: &Value, key: &str| cut[key].as_u64().unwrap() as f64 / CLOCK;
    edit(
        (1..20)
            .step_by(2)
            .map(|i| {
                let cut = &cuts[i % 2];
                json!({"action":"set","index":i,
                    "fade_in":fade(cut, "fade_in_frames"),
                    "fade_out":fade(cut, "fade_out_frames")})
            })
            .collect(),
    );
    let after = render("groove");
    let peak = |pcm: &[u8], frames: std::ops::Range<usize>| {
        pcm[frames.start * 6..frames.end * 6]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|v| i64::from(i32::from_le_bytes([0, v[0], v[1], v[2]]).unsigned_abs()))
            .max()
            .unwrap()
    };
    let slots = after[44..]
        .as_chunks::<{ 24000 * 6 }>()
        .0
        .iter()
        .zip(before[44..].as_chunks::<{ 24000 * 6 }>().0);
    for (i, (slot, raw)) in slots.enumerate() {
        let (a, b) = span(&cuts[i % 2], 48000);
        let len = (b - a) as usize;
        let end = len * 6;
        assert!(slot[600..end - 600].iter().any(|&v| v != 0));
        assert!(slot[end..].iter().all(|&v| v == 0));
        for edge in [0, end - 6] {
            let pos = 44 + i * slot.len() + edge;
            assert_eq!(before[pos..pos + 6] == [0; 6], i % 2 == 0);
            assert_eq!(&slot[edge..edge + 6], &[0; 6]);
        }
        // The first 1 ms from the detected attack: suggested fades must not
        // eat a strike just because the cut starts slightly before it.
        let strike = (onsets[i % 2] - a) as usize;
        let attack = strike..(strike + 48).min(len);
        let unfaded = peak(raw, attack.clone());
        let rendered = peak(slot, attack);
        assert!(unfaded > 0, "slot {i}");
        assert!(
            rendered * 10 >= unfaded * 9,
            "slot {i}: first attack {rendered} < 90% of unfaded {unfaded}"
        );
    }
    cli(dir, &["undo", "p"], true);
    assert_eq!(project(), unfaded);
    cli(dir, &["undo", "p"], true);
    assert_eq!(project(), original);
    assert_eq!(fs::read(dir.join("voice.wav")).unwrap(), wav);
    assert_eq!(assets(dir), staged);
}

#[test]
fn silence_is_empty_and_malformed_wavs_fail_without_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let _ = write_wav(dir, "silent.wav", &vec![0; RATE as usize]);
    let report = cli(dir, &["audio", "slices", "silent.wav"], true);
    for key in ["transients", "tone", "cuts", "loops", "regions"] {
        assert_eq!(report[key], json!([]), "{key}");
    }
    let full = write_wav(dir, "full.wav", &pitched());
    let bad: [(&str, &[u8]); 2] = [("empty.wav", &[]), ("short.wav", &full[..99])];
    for (name, bytes) in bad {
        fs::write(dir.join(name), bytes).unwrap();
        cli(dir, &["audio", "slices", name], false);
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 4);
}

#[test]
fn longer_than_thirty_seconds_is_refused_not_truncated() {
    let tmp = tempfile::tempdir().unwrap();
    write_wav(tmp.path(), "long.wav", &vec![0; RATE as usize * 30 + 1]);
    let reply = cli(tmp.path(), &["audio", "slices", "long.wav"], false);
    assert!(reply["error"].as_str().unwrap().contains("30 seconds"));
}

#[test]
fn below_eight_kilohertz_is_refused_and_the_floor_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let below = wav_bytes(7_999, 1, 16, false, &vec![0u8; 7_999 * 2]);
    fs::write(dir.join("below.wav"), below).unwrap();
    let reply = cli(dir, &["audio", "slices", "below.wav"], false);
    assert!(reply["error"].as_str().unwrap().contains("8000 Hz"));
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);

    let samples: Vec<i16> = (0..8_000)
        .map(|i| {
            let t = i as f64 / 8_000.;
            (0.5 * (TAU * 400. * t).sin() * 32_767.).round() as i16
        })
        .collect();
    let floor = wav_bytes(8_000, 1, 16, false, &pcm16(&samples));
    fs::write(dir.join("floor.wav"), floor).unwrap();
    let report = cli(dir, &["audio", "slices", "floor.wav"], true);
    assert_eq!(report["action"], "slices");
    assert_eq!(report["frames"], 8_000);
    assert_eq!(report["sample_rate"], 8_000);
    assert_eq!(report["analysis_rate"], 48_000);
    assert_eq!(report["analysis_frames"], 48_000);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn exactly_thirty_seconds_at_44100_has_the_full_analysis_span() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let rate = RATE;
    let frames = 30 * rate as usize;
    let fade = 0.004;
    let samples: Vec<i16> = (0..frames)
        .map(|i| {
            let t = i as f64 / f64::from(rate);
            let head = (t / fade).clamp(0., 1.);
            let tail = (((frames - 1 - i) as f64 / f64::from(rate)) / fade).clamp(0., 1.);
            (0.5 * head * tail * (TAU * 440. * t).sin() * 32_767.).round() as i16
        })
        .collect();
    write_wav(dir, "exact.wav", &samples);
    let report = cli(dir, &["audio", "slices", "exact.wav"], true);
    assert_eq!(report["action"], "slices");
    assert_eq!(report["frames"], 1_323_000);
    assert_eq!(report["sample_rate"], 44_100);
    assert_eq!(report["analysis_rate"], 48_000);
    assert_eq!(report["analysis_frames"], 1_440_000);
    let cuts = report["cuts"].as_array().unwrap();
    let last = cuts.iter().map(|row| span(row, 1_440_000).1).max();
    assert_eq!(last, Some(1_440_000));
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn stereo_float_above_48k_uses_both_channels() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let rate = 96_000u32;
    let frames = rate as usize * 3 / 2;
    let mut samples = vec![[0.0f32; 2]; frames];
    for (onset, channel, hz) in [(0.25, 0usize, 200.), (0.75, 1usize, 300.)] {
        let start = (onset * f64::from(rate)).round() as usize;
        let length = (0.18 * f64::from(rate)).round() as usize;
        let duration = length as f64 / f64::from(rate);
        for n in 0..length {
            let t = n as f64 / f64::from(rate);
            let env = (t / 0.03).clamp(0., 1.) * ((duration - t) / 0.06).clamp(0., 1.);
            let body = 0.45 + 0.25 * (-(t - 0.03).max(0.) / 0.09).exp();
            samples[start + n][channel] = (0.75 * env * body * (TAU * hz * t).sin()) as f32;
        }
    }
    let mut data = Vec::with_capacity(frames * 8);
    for [left, right] in samples {
        data.extend(left.to_le_bytes());
        data.extend(right.to_le_bytes());
    }
    fs::write(
        dir.join("stereo96.wav"),
        wav_bytes(rate, 2, 32, true, &data),
    )
    .unwrap();
    let report = cli(dir, &["audio", "slices", "stereo96.wav"], true);
    assert_eq!(report["frames"], 144_000);
    assert_eq!(report["sample_rate"], 96_000);
    assert_eq!(report["analysis_rate"], 48_000);
    assert_eq!(report["analysis_frames"], 72_000);
    let hits = report["transients"].as_array().unwrap();
    for (onset, label) in [(0.25, "left"), (0.75, "right")] {
        assert!(
            hits.iter().any(|row| {
                let frame = row["frame"].as_u64().unwrap();
                let confidence = row["confidence"].as_f64().unwrap();
                (frame as f64 / 48_000. - onset).abs() <= 0.06
                    && confidence > 0.
                    && confidence <= 1.
            }),
            "missing {label}-channel hit: {hits:?}"
        );
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn zero_frame_wav_is_refused_as_empty_data() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = wav_bytes(44_100, 1, 16, false, &[]);
    fs::write(dir.join("zero.wav"), bytes).unwrap();
    let reply = cli(dir, &["audio", "slices", "zero.wav"], false);
    let error = reply["error"].as_str().unwrap();
    assert!(error.contains("Empty WAV data"), "{error}");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}
