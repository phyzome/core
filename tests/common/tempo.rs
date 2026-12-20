use serde_json::json;
use std::{fs, path::Path};

/// A single dry audio clip at beat two in an eight-beat, 120 BPM score.
/// Tempo moves the clip but must not retime any of its source-relative data.
pub fn check_clip(dir: &Path, frames: usize, cli: impl Fn(&[&str])) {
    let render = |name: &str| {
        cli(&["render", "p.json", name]);
        fs::read(dir.join(name).join("mix.wav")).unwrap()
    };
    let flat = render("flat");
    let reference = &flat[44 + 48000 * 6..44 + (48000 + frames) * 6];
    assert!(reference.iter().any(|&b| b != 0));
    for (name, map, start) in [
        ("step", json!([{"beat":1,"bpm":90}]), 56000),
        (
            "ramp",
            json!([{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]),
            38925,
        ),
    ] {
        let op = json!({"op":"tempo","bpm":120,"tempo_map":map});
        cli(&["edit", "p.json", &op.to_string()]);
        let wav = render(name);
        let pcm = &wav[44..];
        assert!(pcm[..start * 6].iter().all(|&b| b == 0));
        assert!(&pcm[start * 6..(start + frames) * 6] == reference);
        assert!(pcm[(start + frames) * 6..].iter().all(|&b| b == 0));
    }
}
