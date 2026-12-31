//! Synthetic clip motion measured on rendered PCM, without cache reuse.
mod common;

use serde_json::{Value, json};
use std::{f64::consts::TAU, fs, path::Path};

const RATE: usize = 48_000;
const N: usize = RATE / 2;
const HZ: f64 = 375.0;
type Frame = [f64; 2];

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(if ok { 0 } else { 1 }),
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap();
    assert_eq!(reply["ok"], ok);
    if !ok {
        assert!(out.stdout.is_empty() && reply["error"].is_string());
    }
    reply
}

fn edit(dir: &Path, change: Value, ok: bool) {
    let batch = json!([{"op":"clip","layer":"tone","change":change}]);
    cli(dir, &["edit", "p", &batch.to_string()], ok);
}

fn set(dir: &Path, mut fields: Value, ok: bool) {
    fields["action"] = json!("set");
    fields["index"] = json!(0);
    edit(dir, fields, ok);
}

fn setup(dir: &Path) {
    // Quadrature avoids mistaking a sine zero-crossing for a silent frame.
    setup_with(dir, |i| {
        let (s, c) = (TAU * HZ * i as f64 / RATE as f64).sin_cos();
        [s, c]
    });
}

fn setup_with(dir: &Path, signal: impl Fn(usize) -> Frame) {
    setup_clip(dir, N, 2, signal);
}

fn setup_clip(dir: &Path, frames: usize, beats: usize, signal: impl Fn(usize) -> Frame) {
    let bytes = (4 * frames) as u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend((RATE as u32).to_le_bytes());
    wav.extend((RATE as u32 * 4).to_le_bytes());
    wav.extend(4_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    for i in 0..frames {
        for x in signal(i) {
            wav.extend(((8192.0 * x).round() as i16).to_le_bytes());
        }
    }
    fs::write(dir.join("tone.wav"), wav).unwrap();
    let score = json!({
        "version":1,"title":"Motion","bpm":120,"beats":beats,"seed":1,
        "layers":[{"id":"tone","voice":"audio","gain":1,"pan":0,"tone":0.5,
                   "space":0,"mute":false,"notes":[],"automation":[]}]
    });
    fs::write(dir.join("p"), score.to_string()).unwrap();
    let asset = cli(dir, &["audio", "import", "p", "tone.wav"], true);
    edit(
        dir,
        json!({"action":"add","clip":{
            "source":asset["source"],"converted":asset["converted"],
            "start":0,"to":frames as f64 / RATE as f64
        }}),
        true,
    );
}

fn harmonic_vowel(hz: f64, frames: usize) -> Vec<f64> {
    let raw: Vec<f64> = (0..frames)
        .map(|i| {
            let t = i as f64 / RATE as f64;
            (1..=50)
                .map(|k| {
                    let f = hz * k as f64;
                    let peak =
                        |center: f64, width: f64| (-0.5 * ((f - center) / width).powi(2)).exp();
                    (0.05 + peak(800., 80.) + 0.8 * peak(1280., 120.)) * (TAU * f * t).sin()
                })
                .sum()
        })
        .collect();
    let peak = raw.iter().map(|x| x.abs()).fold(0., f64::max);
    raw.iter().map(|x| 0.8 * x / peak).collect()
}

fn stem(dir: &Path, name: &str) -> Vec<Frame> {
    cli(dir, &["render", "p", name], true);
    let wav = fs::read(dir.join(name).join("stems/tone.wav")).unwrap();
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(wav.len(), 44 + 6 * RATE);
    let word = |b: &[u8]| {
        let signed = i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8;
        f64::from(signed) / 8_388_608.0
    };
    wav[44..]
        .as_chunks::<6>()
        .0
        .iter()
        .map(|b| [word(b), word(&b[3..])])
        .collect()
}

fn render(dir: &Path, name: &str, len: usize) -> Vec<Frame> {
    let mut pcm = stem(dir, name);
    // One zero endpoint at each end belongs to the clip, not the score pad.
    let active = |x: &Frame| *x != [0.0; 2];
    assert_eq!(pcm.iter().position(active), Some(1), "{name}");
    assert_eq!(pcm.iter().rposition(active), Some(len - 2), "{name}");
    assert_eq!(pcm[len - 1], [0.0; 2]);
    for (i, pair) in pcm.windows(2).enumerate() {
        for ch in 0..2 {
            let jump = (pair[1][ch] - pair[0][ch]).abs();
            // A quarter-scale 750 Hz sinusoid steps by at most 0.025.
            assert!(jump < 0.08, "{name}: jump {jump} at frame {i}, ch {ch}");
        }
    }
    pcm.truncate(len);
    pcm
}

// Mean frequency over a 60 ms window from interpolated positive crossings.
fn check_pitch(pcm: &[Frame], fraction: f64, expected: f64, tolerance: f64) {
    let center = (pcm.len() as f64 * fraction).round() as usize;
    let crossings: Vec<_> = pcm[center - 1440..center + 1440]
        .windows(2)
        .enumerate()
        .filter_map(|(i, pair)| {
            let (a, b) = (pair[0][0], pair[1][0]);
            (a <= 0.0 && b > 0.0).then_some(i as f64 - a / (b - a))
        })
        .collect();
    assert!(crossings.len() >= 8);
    let cycles = crossings.len() - 1;
    let hz = RATE as f64 * cycles as f64 / (crossings[cycles] - crossings[0]);
    assert!((hz - expected).abs() < tolerance, "{hz} Hz vs {expected}");
}

fn undo(dir: &Path, original: &[u8]) {
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

#[test]
fn vocal_formants_and_fundamental_move_independently() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    setup_with(dir, |i| {
        let mut x = 0.;
        for k in 1..=50 {
            let f = 80. * k as f64;
            let peak = |center: f64, width: f64| (-0.5 * ((f - center) / width).powi(2)).exp();
            let amp = 0.05 + peak(800., 80.) + 0.8 * peak(1280., 120.);
            x += amp * (TAU * f * i as f64 / RATE as f64).sin();
        }
        [x / 7.; 2]
    });
    let original = fs::read(dir.join("p")).unwrap();
    for bad in [json!(-0.01), json!(1.01), json!(null), json!(true)] {
        set(dir, json!({"formant_preservation":bad}), false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
    let dry = stem(dir, "dry");
    set(dir, json!({"formant_preservation":1}), true);
    assert!(stem(dir, "unity") == dry);
    undo(dir, &original);
    for (name, pitch, f0) in [("down", -12, 40), ("up", 12, 160)] {
        set(dir, json!({"pitch":pitch}), true);
        let shifted = fs::read(dir.join("p")).unwrap();
        assert!(!String::from_utf8_lossy(&shifted).contains("formant_preservation"));
        let plain = stem(dir, &format!("{name}-plain"));
        set(dir, json!({"formant_preservation":1}), true);
        let wet = stem(dir, name);
        assert!(wet == stem(dir, &format!("{name}-repeat")));
        assert!(wet[N..].iter().all(|x| *x == [0.; 2]));
        assert!(wet.windows(2).all(|x| (x[0][0] - x[1][0]).abs() < 0.2));
        // 300 ms contains whole cycles of all three fundamentals. Infer
        // pitch from waveform repetition, not from a resonance maximum.
        let hz = repeating_hz(&wet);
        assert!((hz - f0 as f64).abs() < 2., "{name}: {hz}");
        // Find each resonance by projection on the expected harmonic grid.
        let peaks = |pcm: &[Frame], scale: usize| {
            let power = |f: usize| {
                let (mut s, mut c) = (0., 0.);
                for (i, frame) in pcm[4800..19200].iter().enumerate() {
                    let (a, b) = (TAU * f as f64 * i as f64 / RATE as f64).sin_cos();
                    s += frame[0] * a;
                    c += frame[0] * b;
                }
                s * s + c * c
            };
            [(480, 1040), (1040, 1680)].map(|(lo, hi)| {
                (1..=50)
                    .map(|k| k * f0)
                    .filter(|&f| (lo * scale / 80..hi * scale / 80).contains(&f))
                    .max_by(|&a, &b| power(a).total_cmp(&power(b)))
                    .unwrap()
            })
        };
        let before = peaks(&plain, f0);
        let after = peaks(&wet, 80);
        eprintln!("{name}: F0 {hz:.2} Hz, peaks {before:?} -> {after:?}");
        for (i, center) in [800, 1280].into_iter().enumerate() {
            assert!(before[i].abs_diff(center * f0 / 80) <= f0);
            assert!(after[i].abs_diff(center) <= 80);
        }
        set(dir, json!({"formant_preservation":0}), true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), shifted);
        assert!(stem(dir, &format!("{name}-off")) == plain);
        cli(dir, &["undo", "p"], true);
        undo(dir, &shifted);
        undo(dir, &original);
    }
}

// Waveform repetition in the steady middle of a one-second stem, using the
// same lag search as the 80 Hz vocal fixture.
fn repeating_hz(pcm: &[Frame]) -> f64 {
    let middle = &pcm[4800..19200];
    let error = |lag: usize| {
        middle[..12000]
            .iter()
            .zip(&middle[lag..])
            .map(|(a, b)| (a[0] - b[0]).powi(2))
            .sum::<f64>()
    };
    let errors: Vec<_> = (239..=1251).map(error).collect();
    let energy: f64 = middle[..12000].iter().map(|x| x[0] * x[0]).sum();
    let lag = 240
        + errors
            .windows(3)
            .position(|e| e[1] < 0.15 * energy && e[1] < e[0] && e[1] <= e[2])
            .expect("no repeating period");
    RATE as f64 / lag as f64
}

#[test]
fn high_vowel_octave_down_keeps_lag_and_fundamental() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    // The 80 Hz fixture misses wide harmonic spacing: at 240 Hz the new
    // 120 Hz fundamental lands where the original has no harmonic.
    let hz = 240.;
    let samples = harmonic_vowel(hz, N);
    setup_with(dir, |i| [samples[i]; 2]);
    set(dir, json!({"pitch":-12}), true);
    let plain = stem(dir, "high-plain");
    set(dir, json!({"formant_preservation":1}), true);
    let wet = stem(dir, "high-wet");
    assert!(wet == stem(dir, "high-repeat"));
    assert!(wet != plain);

    let expected = hz / 2.;
    let detected = repeating_hz(&wet);
    eprintln!("{hz} Hz down an octave: repeating waveform gives {detected:.2} Hz");
    assert!(
        (detected - expected).abs() < 2.,
        "{detected:.2} Hz vs {expected} Hz"
    );

    // Hann-windowed 300 ms projection on the new fundamental. Preserve it
    // within 6 dB of the plain octave-down render; the unsupported low band
    // cuts it by roughly 18 dB in the uncorrected envelope.
    let fundamental = |pcm: &[Frame]| {
        let (mut re, mut im) = (0., 0.);
        for (i, frame) in pcm[4800..19200].iter().enumerate() {
            let w = 0.5 - 0.5 * (TAU * i as f64 / 14400.).cos();
            let (s, c) = (TAU * expected * i as f64 / RATE as f64).sin_cos();
            re += w * c * frame[0];
            im += w * s * frame[0];
        }
        re.hypot(im)
    };
    let before = fundamental(&plain);
    let after = fundamental(&wet);
    let change_db = 20. * (after / before).log10();
    eprintln!("{expected} Hz fundamental relative to plain: {change_db:+.2} dB");
    assert!(
        change_db.abs() <= 6.,
        "{expected} Hz fundamental changed {change_db:+.2} dB"
    );
}

#[test]
fn fixed_pitch_and_stretch_are_independent_and_undo_exactly() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    setup(dir);
    let original = fs::read(dir.join("p")).unwrap();
    set(dir, json!({"pitch":12}), true);
    let raised = render(dir, "raised", N);
    check_pitch(&raised, 0.5, 2.0 * HZ, 2.0);
    let again = render(dir, "again", N);
    assert!(raised == again, "uncached renders differ");
    undo(dir, &original);
    set(dir, json!({"stretch":1.5}), true);
    let longer = render(dir, "longer", 3 * N / 2);
    check_pitch(&longer, 0.5, HZ, 2.0);
    undo(dir, &original);
}

fn ramp(a: f64, b: f64) -> Value {
    json!([{"at":0,"value":a},{"at":1,"value":b}])
}

#[test]
fn curves_override_fixed_values_and_follow_output_time() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    setup(dir);
    let original = fs::read(dir.join("p")).unwrap();
    set(dir, json!({"speed":2,"speed_curve":ramp(0.5,1.5)}), true);
    let speed = render(dir, "speed", N);
    check_pitch(&speed, 0.25, HZ * 0.75, 12.0);
    check_pitch(&speed, 0.75, HZ * 1.25, 12.0);
    undo(dir, &original);

    set(dir, json!({"pitch":-12,"pitch_curve":ramp(0.0,12.0)}), true);
    let pitch = render(dir, "pitch", N);
    check_pitch(&pitch, 0.25, HZ * 0.25_f64.exp2(), 12.0);
    check_pitch(&pitch, 0.75, HZ * 0.75_f64.exp2(), 12.0);
    undo(dir, &original);

    set(
        dir,
        json!({"stretch":2,"stretch_curve":ramp(1.0,2.0)}),
        true,
    );
    // Integral of 1/(1+u) over the clip is ln(2), not 1/mean(stretch).
    let frames = (N as f64 / 2.0_f64.ln()).round() as usize;
    let stretch = render(dir, "stretch", frames);
    check_pitch(&stretch, 0.5, HZ, 2.0);
    undo(dir, &original);
}

#[test]
fn neutral_curve_exposes_the_240_frame_declick_at_both_cuts() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    setup(dir);
    set(dir, json!({"pitch_curve":ramp(0.0,0.0)}), true);
    let pcm = render(dir, "neutral", N);
    for i in 0..=256 {
        let gain = (TAU * i.min(240) as f64 / 960.0).sin().powi(2);
        for [l, r] in [pcm[i], pcm[N - 1 - i]] {
            assert!((l.hypot(r) - 0.25 * gain).abs() < 0.0001, "edge {i}");
        }
    }
}

#[test]
fn split_integrates_source_time_and_rescales_curves() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    setup(dir);
    set(
        dir,
        json!({
            "speed_curve":ramp(0.5,1.5),"stretch_curve":ramp(1.0,1.0),
            "pitch_curve":[{"at":0,"value":0},{"at":0.25,"value":4},{"at":1,"value":-2}]
        }),
        true,
    );
    let before = fs::read(dir.join("p")).unwrap();
    edit(dir, json!({"action":"split","index":0,"at":0.25}), true);
    let score: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    let clips = score["layers"][0]["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2);
    let (left, right) = (&clips[0], &clips[1]);
    // First half averages 0.75 speed, consuming 0.1875 s of source.
    assert_eq!(left["to"], 0.1875);
    assert_eq!(right["from"], 0.1875);
    assert_eq!(right["start"], 0.25);
    for (field, value) in [
        ("speed_curve", 1.0),
        ("pitch_curve", 2.0),
        ("stretch_curve", 1.0),
    ] {
        let end = left[field].as_array().unwrap().last().unwrap();
        assert_eq!(end["at"], 1.0);
        assert_eq!(end["value"], value);
        assert_eq!(right[field][0]["at"], 0.0);
        assert_eq!(right[field][0]["value"], value);
    }
    assert_eq!(left["pitch_curve"][1]["at"], 0.5);
    let pcm = render(dir, "split", N);
    assert_eq!(pcm[N / 2 - 1], [0.0; 2]);
    assert_eq!(pcm[N / 2], [0.0; 2]);
    assert_ne!(pcm[N / 2 - 2], [0.0; 2]);
    assert_ne!(pcm[N / 2 + 1], [0.0; 2]);
    undo(dir, &before);
}

#[test]
fn malformed_motion_never_changes_the_project() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    setup(dir);
    let original = fs::read(dir.join("p")).unwrap();
    let too_many: Vec<_> = (0..=64)
        .map(|i| json!({"at":i as f64 / 64.0,"value":1}))
        .collect();
    for fields in [
        json!({"pitch":49}),
        json!({"pitch":-49}),
        json!({"stretch":0.05}),
        json!({"stretch":17}),
        json!({"stretch":3}), // valid ratio, but longer than the score
        json!({"pitch":null}),
        json!({"stretch":null}),
        json!({"pitch_curve":null}),
        json!({"stretch_curve":null}),
        json!({"speed_curve":null}),
        json!({"pitch":1,"pitch_units":"Hz"}),
        json!({"pitch_curve":[{"at":0,"value":0,"extra":1},{"at":1,"value":1}]}),
        json!({"pitch_curve":[{"at":0,"value":null},{"at":1,"value":1}]}),
        json!({"pitch_curve":ramp(0.0,49.0)}),
        json!({"stretch_curve":ramp(0.0,1.0)}),
        json!({"speed_curve":ramp(1.0,17.0)}),
        json!({"speed_curve":[{"at":0,"value":1}]}),
        json!({"stretch_curve":too_many}),
        json!({"pitch_curve":[{"at":0.1,"value":0},{"at":1,"value":1}]}),
        json!({"pitch_curve":[{"at":0,"value":0},{"at":0.9,"value":1}]}),
        json!({"speed_curve":[{"at":0,"value":1},{"at":0,"value":2},{"at":1,"value":1}]}),
    ] {
        set(dir, fields, false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
}

// Explicit full-length check for the reverse two-pass preservation path.
// 120 s is the maximum score length; dry audio adds no four-second tail.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "explicit 120 s reversed preservation render with macOS time -l"]
fn maximum_duration_reversed_preservation_cost() {
    use std::io::{Read, Seek, SeekFrom};
    const SECONDS: usize = 120;
    const FRAMES: usize = RATE * SECONDS;
    const WALL_LIMIT_SECONDS: f64 = 2. * SECONDS as f64;
    const PEAK_RSS_LIMIT_BYTES: u64 = 512 * 1024 * 1024;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let second = harmonic_vowel(240., RATE);
    setup_clip(dir, FRAMES, 2 * SECONDS, |i| [second[i % RATE]; 2]);
    set(
        dir,
        json!({"pitch":-12,"reverse":true,"formant_preservation":1}),
        true,
    );

    let start = std::time::Instant::now();
    let out = std::process::Command::new("/usr/bin/time")
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env("PHYZOME_CACHE", "off")
        .env("PHYZOME_CACHE_DIR", dir.join(".phyzome-cache"))
        .env_remove("PHYZOME_CACHE_LOG")
        .env_remove("PHYZOME_CACHE_MAX_BYTES")
        .args(["-l", env!("CARGO_BIN_EXE_phyzome"), "render", "p", "max"])
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    let stats = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stats}");
    let peak_rss: u64 = stats
        .lines()
        .find_map(|line| line.trim().strip_suffix(" maximum resident set size"))
        .expect("missing render RSS")
        .trim()
        .parse()
        .unwrap();
    eprintln!("{SECONDS} s reversed preservation: {elapsed:?}, peak RSS {peak_rss} bytes");
    let expected_len = (44 + 6 * FRAMES) as u64;
    for file in ["stems/tone.wav", "mix.wav"] {
        let path = dir.join("max").join(file);
        assert_eq!(fs::metadata(&path).unwrap().len(), expected_len, "{file}");
    }
    let mut mix = fs::File::open(dir.join("max/mix.wav")).unwrap();
    mix.seek(SeekFrom::Start(44 + (6 * FRAMES / 2) as u64))
        .unwrap();
    let mut middle = [0u8; 4096];
    mix.read_exact(&mut middle).unwrap();
    assert!(
        middle.iter().any(|&byte| byte != 0),
        "rendered mix is silent"
    );

    assert!(
        elapsed.as_secs_f64() < WALL_LIMIT_SECONDS,
        "render took {elapsed:?}, limit {WALL_LIMIT_SECONDS} s"
    );
    assert!((1..=PEAK_RSS_LIMIT_BYTES).contains(&peak_rss));
}
