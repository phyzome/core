use super::*;

fn analyze_pcm(samples: &[i16], channels: u16) -> Value {
    analyze_at(samples, channels, 48_000)
}

fn analyze_at(samples: &[i16], channels: u16, rate: u32) -> Value {
    let tmp = tempfile::tempdir().unwrap();
    let wav = wav_bytes(rate, channels, 16, false, &pcm16(samples));
    fs::write(tmp.path().join("test.wav"), wav).unwrap();
    cli(tmp.path(), &["audio", "slices", "test.wav"], true)
}

fn noise() -> impl Iterator<Item = f64> {
    let mut state = 321u32;
    std::iter::from_fn(move || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        Some(state as i32 as f64 / 2147483648.)
    })
}

#[test]
fn short_hits_keep_their_post_roll_on_a_quiet_bed() {
    for rate in [48_000usize, 44_100] {
        for channels in [1, 2] {
            for width in [1, rate / 500] {
                // Independent interleaved samples at about -70 dBFS RMS.
                let mut x: Vec<i16> = noise()
                    .take(rate * channels)
                    .map(|v| (18. * v).round() as i16)
                    .collect();
                for frame in rate / 4..rate / 4 + width {
                    x[frame * channels + channels - 1] = 30000;
                }
                let report = analyze_at(&x, channels as u16, rate as u32);
                let cuts = regions(&report, "cuts");
                assert_eq!(cuts.len(), 1, "{rate}/{channels}/{width}: {report}");
                let (a, b) = cuts[0];
                assert!(b - a >= 480 && a <= 12000 && b >= 12096, "{report}");
            }
        }
    }
}

#[test]
fn close_strikes_survive_early_crossings() {
    let mut x = vec![0; 6000];
    let strikes = [960, 1440, 1920, 2440];
    for p in strikes {
        for (i, sample) in x[p..p + 2400].iter_mut().enumerate() {
            let v = if i < 96 {
                0.5
            } else {
                0.039 - 0.01 * i as f64 / 2400.
            };
            *sample = (v * 32768.) as i16;
        }
    }
    // Moving the split before 1920 back 20 frames would strand hit two.
    for p in [1920, 2440] {
        x[p - 21..p - 19].fill(0);
    }
    let report = analyze_pcm(&x, 1);
    let cuts = regions(&report, "cuts");
    assert!(cuts.iter().all(|&(a, b)| b - a >= 480));
    for (i, p) in strikes.into_iter().enumerate() {
        assert_eq!(report["transients"][i]["frame"], p, "{report}");
        assert!(
            cuts.iter().any(|&(a, b)| (a..b).contains(&(p as u64))),
            "{report}"
        );
    }
}

#[test]
fn synthetic_consonant_vowel_breath_and_click() {
    let mut x = vec![0; 48_000];
    let mut previous = 0.;
    let mut low = 0.;
    for (i, n) in noise().take(x.len()).enumerate() {
        low += 0.14 * (n - low);
        x[i] = match i {
            4800..9600 => (6000. * (n - previous)) as i16,
            9600..24000 => (12000. * (TAU * i as f64 / 240.).sin()) as i16,
            28800..38400 => (10000. * low) as i16,
            43210 => 30000,
            _ => 0,
        };
        previous = n;
    }
    let report = analyze_pcm(&x, 1);
    let regions = report["regions"].as_array().unwrap();
    for (kind, start, end) in [
        ("unvoiced_consonant", 4800, 9600),
        ("stable_vowel", 9600, 24000),
        ("syllable", 4800, 24000),
        ("breath", 28800, 38400),
        ("percussive", 43210, 43211),
    ] {
        assert!(
            regions.iter().any(|row| {
                let (a, b) = span(row, 48000);
                row["kind"] == kind && a.abs_diff(start) <= 480 && b.abs_diff(end) <= 480
            }),
            "{kind}: {regions:?}"
        );
    }
}

#[test]
fn sustained_high_crest_noise_is_not_a_strike() {
    let mut rng = noise();
    let mut x: Vec<i16> = (0..4800)
        .map(|_| (1400. * rng.by_ref().take(12).sum::<f64>()) as i16)
        .collect();
    x[240] = 16000;
    let mean = x[..480].iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / 480.;
    assert!(f64::from(x[240]).powi(2) > 16. * mean);
    let report = analyze_pcm(&x, 1);
    let rows = report["regions"].as_array().unwrap();
    assert!(rows.iter().all(|r| r["kind"] != "percussive"));
    assert!(rows.iter().any(|r| r["kind"] == "unvoiced_consonant"));
}

#[test]
fn only_exposed_tail_gets_a_fade_and_rendered_step_shrinks() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut x = vec![0; 4800];
    x[960..4776].fill(15000);
    x[4776..].fill(1280); // 0.0390625, just below the hard limit
    let wav = wav_bytes(48000, 1, 16, false, &pcm16(&x));
    fs::write(dir.join("hit.wav"), wav).unwrap();
    let report = cli(dir, &["audio", "slices", "hit.wav"], true);
    let cut = &report["cuts"][0];
    let (a, b) = span(cut, 4800);
    assert_eq!(b, 4800);
    assert_eq!(cut["fade_in_frames"], 0);
    assert_eq!(cut["fade_out_frames"], 94);
    x[4776..].fill(640);
    assert_eq!(analyze_pcm(&x, 1)["cuts"][0]["fade_out_frames"], 47);

    let score = json!({"title":"Hit","bpm":120,"beats":4,"seed":3,
        "layers":[{"id":"hit","voice":"audio"}]});
    cli(dir, &["new", "p", &score.to_string()], true);
    let asset = cli(dir, &["audio", "import", "p", "hit.wav"], true);
    let fade = cut["fade_out_frames"].as_f64().unwrap() / CLOCK;
    let edits: Vec<_> = [0., fade]
        .into_iter()
        .enumerate()
        .map(|(i, seconds)| {
            json!({"op":"clip","layer":"hit","change":{"action":"add","clip":{
                "start":i,"source":asset["source"],"converted":asset["converted"],
                "from":cut["start_seconds"],"to":cut["end_seconds"],"fade_out":seconds}}})
        })
        .collect();
    cli(dir, &["edit", "p", &json!(edits).to_string()], true);
    cli(dir, &["render", "p", "out"], true);
    let mix = fs::read(dir.join("out/mix.wav")).unwrap();
    let last = 44 + (b - a - 1) as usize * 6;
    assert_ne!(&mix[last..last + 6], &[0; 6]);
    let faded = last + 48000 * 6;
    assert_eq!(&mix[faded..faded + 6], &[0; 6]);
}

#[test]
fn short_pre_noise_does_not_become_a_separate_cut() {
    let mut x = vec![0; 9600];
    for (v, n) in x[4800..4872].iter_mut().zip(noise()) {
        *v = (2000. * n) as i16;
    }
    x[4872..7272].fill(16000);
    let report = analyze_pcm(&x, 1);
    let cuts = regions(&report, "cuts");
    assert_eq!(cuts.len(), 1, "{report}");
    let (a, b) = cuts[0];
    assert!(b - a >= 480 && (a..b).contains(&4872));
}

#[test]
fn slide_has_one_tone_and_no_interior_cut() {
    let mut x = vec![0; 48000];
    for (i, s) in x[4800..43200].iter_mut().enumerate() {
        let t = i as f64 / CLOCK;
        *s = (12000. * (TAU * (180. * t + 75. * t * t)).sin()) as i16;
    }
    let report = analyze_pcm(&x, 1);
    assert_eq!(report["tone"].as_array().unwrap().len(), 1);
    let note = &report["tone"][0];
    let (start, end) = span(note, 48000);
    assert!(
        start.abs_diff(4800) <= 960 && end.abs_diff(43200) <= 960,
        "{note}"
    );
    // Median observation of a linear sweep, not either endpoint.
    let hz = note["hz"].as_f64().unwrap();
    assert!((hz - 240.).abs() < 5., "{note}");
    let midi = 69. + 12. * (hz / 440.).log2();
    assert!((note["midi"].as_f64().unwrap() - midi).abs() < 0.001);
    assert!((note["cents"].as_f64().unwrap() - 100. * (midi - midi.round())).abs() < 0.01);
    let cuts = regions(&report, "cuts");
    assert_eq!(cuts.len(), 1);
    let (a, b) = cuts[0];
    assert!(a.abs_diff(4800) <= 96 && b.abs_diff(43200) <= 96);
    for key in ["hz", "midi", "cents"] {
        assert_eq!(report["cuts"][0][key], note[key]);
    }
    let (l, r) = (x[a as usize] as i32, x[b as usize - 1] as i32);
    assert!(l.abs().max(r.abs()).max((l - r).abs()) <= 32);
}

#[test]
fn noisy_strike_and_quiet_second_channel_veto() {
    let mut x: Vec<_> = noise().take(24000).map(|n| (n * 1200.) as i16).collect();
    x[9600] = 31000;
    let report = analyze_pcm(&x, 1);
    assert!(
        report["transients"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["frame"].as_u64().unwrap().abs_diff(9600) <= 96)
    );
    assert_eq!(report["loops"], json!([]));
    let tone: Vec<_> = (0..24000)
        .map(|i| (16000. * (TAU * i as f64 / 240.).sin()) as i16)
        .collect();
    assert!(!regions(&analyze_pcm(&tone, 1), "loops").is_empty());
    let stereo: Vec<_> = tone
        .iter()
        .zip(noise())
        .flat_map(|(&s, n)| [s, (n * 32.) as i16])
        .collect();
    assert_eq!(analyze_pcm(&stereo, 2)["loops"], json!([]));
}

#[test]
fn nonfinite_float_is_rejected_before_analysis() {
    let tmp = tempfile::tempdir().unwrap();
    let wav = wav_bytes(48000, 1, 32, true, &f32::NAN.to_le_bytes());
    fs::write(tmp.path().join("bad.wav"), wav).unwrap();
    let reply = cli(tmp.path(), &["audio", "slices", "bad.wav"], false);
    assert!(reply["error"].as_str().unwrap().contains("Non-finite"));
}

fn bursts(seconds: usize) -> Vec<i16> {
    // Keep the detector busy between attacks with a quiet voiced bed.
    let mut x: Vec<_> = (0..48_000 * seconds)
        .map(|i| (1500. * (TAU * i as f64 / 240.).sin()) as i16)
        .collect();
    for burst in x.chunks_mut(960) {
        for (i, s) in burst[..48].iter_mut().enumerate() {
            *s = (20000. * (TAU * i as f64 / 120.).cos()) as i16;
        }
    }
    x
}

#[test]
fn dense_hits_are_capped_and_sorted() {
    let report = analyze_pcm(&bursts(2), 1);
    let hits = report["transients"].as_array().unwrap();
    assert_eq!(hits.len(), 64);
    for pair in hits.windows(2) {
        assert!(pair[0]["frame"].as_u64().unwrap() < pair[1]["frame"].as_u64().unwrap());
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "explicit maximum-duration slice analysis with macOS time -l"]
fn dense_onset_cost() {
    let tmp = tempfile::tempdir().unwrap();
    let x = bursts(30);
    let wav = wav_bytes(48000, 1, 16, false, &pcm16(&x));
    fs::write(tmp.path().join("dense.wav"), wav).unwrap();
    let start = std::time::Instant::now();
    let out = std::process::Command::new("/usr/bin/time")
        .current_dir(tmp.path())
        .env("LC_ALL", "C")
        .env("PHYZOME_CACHE", "off")
        .env("PHYZOME_CACHE_DIR", tmp.path().join("cache"))
        .args([
            "-l",
            env!("CARGO_BIN_EXE_phyzome"),
            "audio",
            "slices",
            "dense.wav",
        ])
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    let stats = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stats}");
    let rss: u64 = stats
        .lines()
        .find_map(|line| line.trim().strip_suffix(" maximum resident set size"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    eprintln!("30 s dense onsets: {elapsed:?}, peak RSS {rss} bytes");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["analysis_frames"], 1_440_000);
    assert_eq!(report["transients"].as_array().unwrap().len(), 64);
    assert!((1..=256 * 1024 * 1024).contains(&rss));
    assert!(elapsed.as_secs_f64() < 30.);
}
