mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(if ok { 0 } else { 1 }),
        "{args:?}: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let (reply, other) = if ok {
        (out.stdout, out.stderr)
    } else {
        (out.stderr, out.stdout)
    };
    assert!(other.is_empty());
    let value: Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(value["ok"], ok);
    if !ok {
        assert!(value["error"].is_string());
    }
    value
}

fn project(dir: &Path) {
    let score = json!({
        "version":1, "title":"Input test", "bpm":120, "beats":4, "seed":7,
        "layers":[{
            "id":"bed", "voice":"poly", "gain":0.25, "pan":0.4, "tone":0.5,
            "space":0, "mute":false, "automation":[],
            "notes":[{"beat":0, "len":1, "key":60, "vel":90}]
        }]
    });
    fs::write(dir.join("p.json"), score.to_string()).unwrap();
}

// One second of mono PCM16 with a half-scale 441 Hz cosine between quiet edges.
fn mono_wav() -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend(88_236_u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(44_100_u32.to_le_bytes());
    wav.extend(88_200_u32.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(88_200_u32.to_le_bytes());
    for i in 0..44_100 {
        let sample = if (4410..39_690).contains(&i) {
            (16_384.0 * (std::f64::consts::TAU * i as f64 / 100.0).cos()).round() as i16
        } else {
            0
        };
        wav.extend(sample.to_le_bytes());
    }
    wav
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[test]
#[cfg(target_os = "linux")]
fn maximum_duration_fails_cleanly_under_a_small_address_space() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    project(dir);
    let original = fs::read(dir.join("p.json")).unwrap();
    // 600 mono frames at 1 Hz: valid WAV, tiny input, 230400000 output bytes.
    let mut wav = mono_wav();
    wav.truncate(1244);
    for (i, value) in [(4, 1236u32), (24, 1), (28, 2), (40, 1200)] {
        wav[i..i + 4].copy_from_slice(&value.to_le_bytes());
    }
    fs::write(dir.join("max.wav"), wav).unwrap();
    let out = std::process::Command::new("sh")
        .current_dir(dir)
        .args([
            "-c",
            r#"ulimit -v 65536 && exec "$@" "#,
            "import",
            env!("CARGO_BIN_EXE_phyzome"),
            "audio",
            "import",
            "p.json",
            "max.wav",
        ])
        .env("PHYZOME_CACHE", "off")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("cannot allocate 48 kHz audio")
    );
    assert!(!dir.join("p.audio").exists());
    assert_eq!(fs::read(dir.join("p.json")).unwrap(), original);
}

fn import(dir: &Path, path: &str, frames: usize) -> Vec<u8> {
    let original = fs::read(dir.join(path)).unwrap();
    let report = cli(dir, &["audio", "import", "p.json", path], true);
    let source = hash(&original);
    assert_eq!(report["source"], source);
    assert_eq!(report["sample_rate"], 48_000);
    assert_eq!(report["frames"], frames);
    assert_eq!(report["length_seconds"], frames as f64 / 48_000.0);
    let store = dir.join("p.audio");
    assert_eq!(
        fs::read(store.join(format!("{source}.wav"))).unwrap(),
        original
    );
    let converted = report["converted"].as_str().unwrap();
    assert_eq!(converted.len(), 64);
    assert!(converted.bytes().all(|b| b.is_ascii_hexdigit()));
    let raw = fs::read(store.join(format!("{converted}.f32"))).unwrap();
    assert_eq!(raw.len(), frames * 8);
    assert_eq!(hash(&raw), converted);
    raw
}

#[test]
#[cfg(target_os = "linux")]
fn interrupted_conversion_write_retries_without_corruption() {
    use std::os::unix::process::ExitStatusExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    project(dir);
    let before = fs::read(dir.join("p.json")).unwrap();
    let wav = mono_wav();
    fs::write(dir.join("in.wav"), &wav).unwrap();
    // POSIX sh counts 512-byte blocks. The WAV fits, but the stereo
    // conversion is interrupted by SIGXFSZ during the second tempfile.
    let status = std::process::Command::new("sh")
        .current_dir(dir)
        .args([
            "-c",
            r#"ulimit -f 200 && exec "$@" "#,
            "import",
            env!("CARGO_BIN_EXE_phyzome"),
            "audio",
            "import",
            "p.json",
            "in.wav",
        ])
        .env("PHYZOME_CACHE", "off")
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(25));
    let store = dir.join("p.audio");
    let source = hash(&wav);
    assert_eq!(fs::read(store.join(format!("{source}.wav"))).unwrap(), wav);
    assert!(!store.join(format!("{source}.conversion")).exists());
    let partial: Vec<_> = fs::read_dir(&store)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(".tmp"))
        .collect();
    assert_eq!(partial.len(), 1);
    assert!((1..384000).contains(&fs::metadata(&partial[0]).unwrap().len()));
    assert!(
        !fs::read_dir(&store).unwrap().any(|e| e
            .unwrap()
            .path()
            .extension()
            .is_some_and(|s| s == "f32"))
    );
    let pcm = import(dir, "in.wav", 48000);
    assert_eq!(
        fs::read(store.join(format!("{source}.conversion"))).unwrap(),
        hash(&pcm).as_bytes()
    );
    assert_eq!(import(dir, "in.wav", 48000), pcm);
    assert_eq!(fs::read(dir.join("p.json")).unwrap(), before);
}

#[test]
fn rendered_pcm24_reimports_sample_for_sample() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    project(dir);
    cli(dir, &["render", "p.json", "out"], true);
    let wav = fs::read(dir.join("out/mix.wav")).unwrap();
    assert_eq!(&wav[34..36], &24_u16.to_le_bytes());
    assert_eq!(&wav[36..40], b"data");
    let pcm = &wav[44..];
    assert_eq!(pcm.len() % 6, 0);
    assert!(pcm.iter().any(|&byte| byte != 0));
    let raw = import(dir, "out/mix.wav", pcm.len() / 6);
    for (word, sample) in pcm.as_chunks::<3>().0.iter().zip(raw.as_chunks::<4>().0) {
        let signed = i32::from_le_bytes([0, word[0], word[1], word[2]]) >> 8;
        assert_eq!(*sample, (signed as f32 / 8_388_608.0).to_le_bytes());
    }
    let probe = cli(dir, &["audio", "probe", "out/mix.wav"], true);
    assert_eq!(probe["channels"], 2);
    assert_eq!(probe["sample_rate"], 48_000);
    assert!(probe["integrated_lufs"].is_number());
}

#[test]
fn mono_probe_and_repeatable_stereo_conversion() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    project(dir);
    fs::write(dir.join("tone.wav"), mono_wav()).unwrap();
    let probe = cli(dir, &["audio", "probe", "tone.wav"], true);
    assert_eq!(probe["channels"], 1);
    assert_eq!(probe["sample_rate"], 44_100);
    assert_eq!(probe["length_seconds"], 1.0);
    assert!((probe["peak_dbfs"].as_f64().unwrap() + 6.0206).abs() < 0.001);
    assert!(probe["integrated_lufs"].is_number());
    for key in ["leading_silence_seconds", "trailing_silence_seconds"] {
        assert!((probe[key].as_f64().unwrap() - 0.1).abs() < 0.002);
    }
    assert!((probe["onsets_seconds"][0].as_f64().unwrap() - 0.1).abs() < 0.006);
    let window = &probe["loudness_windows"][0];
    assert_eq!(window["start_seconds"], 0.0);
    assert_eq!(window["end_seconds"], 1.0);
    assert!((window["rms_dbfs"].as_f64().unwrap() + 10.0).abs() < 0.01);

    let raw = import(dir, "tone.wav", 48_000);
    assert_eq!(import(dir, "tone.wav", 48_000), raw);
    for (i, frame) in raw.as_chunks::<8>().0.iter().enumerate() {
        assert_eq!(frame[..4], frame[4..]);
        if (6000..42_000).contains(&i) {
            let expected = 0.5 * (std::f64::consts::TAU * 441.0 * i as f64 / 48_000.0).cos();
            let actual = f32::from_le_bytes(frame[..4].try_into().unwrap());
            assert!((f64::from(actual) - expected).abs() < 0.0001);
        }
    }
}

#[test]
fn truncated_pcm_is_refused_by_both_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    project(dir);
    fs::write(dir.join("broken.wav"), &mono_wav()[..101]).unwrap();
    cli(dir, &["audio", "probe", "broken.wav"], false);
    cli(dir, &["audio", "import", "p.json", "broken.wav"], false);
}

#[cfg(unix)]
#[test]
fn import_never_follows_a_symlinked_store() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    project(dir);
    fs::write(dir.join("tone.wav"), mono_wav()).unwrap();
    let target = dir.join("target");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, dir.join("p.audio")).unwrap();
    cli(dir, &["audio", "import", "p.json", "tone.wav"], false);
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
}

#[test]
fn corrupt_same_size_destinations_are_neither_trusted_nor_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let wav = mono_wav();
    project(tmp.path());
    fs::write(tmp.path().join("tone.wav"), &wav).unwrap();
    let raw = import(tmp.path(), "tone.wav", 48_000);
    for (ext, mut bytes) in [("wav", wav), ("f32", raw)] {
        let case = tempfile::tempdir().unwrap();
        let dir = case.path();
        project(dir);
        fs::write(dir.join("tone.wav"), mono_wav()).unwrap();
        let store = dir.join("p.audio");
        fs::create_dir(&store).unwrap();
        let destination = store.join(format!("{}.{ext}", hash(&bytes)));
        bytes[100] ^= 1;
        fs::write(&destination, &bytes).unwrap();
        cli(dir, &["audio", "import", "p.json", "tone.wav"], false);
        assert_eq!(fs::read(destination).unwrap(), bytes);
    }
}
