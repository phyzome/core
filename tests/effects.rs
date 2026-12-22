//! Crush, fold, hard clip, the synced delay and the ping-pong delay, measured
//! on rendered stems. Audio-clip layers give known inputs.
mod common;

use serde_json::{Value, json};
use std::{f64::consts::TAU, fs, path::Path};

const RATE: usize = 48_000;
/// Two seconds: four beats at 120 BPM.
const N: usize = 2 * RATE;
/// Layer gain of the clip rigs. The effects come before the fader, so a
/// stem divided by this is the effect's own output, in full scale units,
/// and nothing reaches the print's common trim.
const GAIN: f64 = 0.2;
/// One 24-bit word, seen through the fader.
const LSB: f64 = 1. / 8_388_608. / GAIN;
const BEAT: usize = 24_000;

type Words = Vec<[i32; 2]>;
type Signal = Vec<[f64; 2]>;

fn cli(dir: &Path, args: &[&str]) -> Value {
    let out = common::phyzome(dir)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn read_stem(dir: &Path, id: &str) -> Words {
    let wav = fs::read(dir.join("stems").join(format!("{id}.wav"))).unwrap();
    let word = |b: &[u8]| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8;
    wav[44..]
        .as_chunks::<6>()
        .0
        .iter()
        .map(|f| [word(&f[..3]), word(&f[3..])])
        .collect()
}

/// Render a score and return one stem per name in `ids`.
fn render(dir: &Path, score: &Value, ids: &[&str]) -> Vec<Words> {
    fs::write(dir.join("p"), score.to_string()).unwrap();
    let out = tempfile::tempdir_in(dir).unwrap();
    let target = out.path().join("print");
    cli(dir, &["render", "p", target.to_str().unwrap()]);
    ids.iter().map(|id| read_stem(&target, id)).collect()
}

/// A project holding one audio clip of `signal` from beat zero.
struct Rig {
    dir: tempfile::TempDir,
    score: Value,
}

impl Rig {
    fn new(signal: &[[f64; 2]]) -> Self {
        Self::with(signal, 2, 120.)
    }

    fn mono(signal: &[f64]) -> Self {
        let frames: Vec<[f64; 2]> = signal.iter().map(|&x| [x; 2]).collect();
        Self::with(&frames, 1, 120.)
    }

    fn with(signal: &[[f64; 2]], channels: u16, bpm: f64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bytes = (signal.len() * 3 * usize::from(channels)) as u32;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + bytes).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(channels.to_le_bytes());
        wav.extend((RATE as u32).to_le_bytes());
        wav.extend((RATE as u32 * 3 * u32::from(channels)).to_le_bytes());
        wav.extend((3 * channels).to_le_bytes());
        wav.extend(24_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(bytes.to_le_bytes());
        for frame in signal {
            for &x in &frame[..usize::from(channels)] {
                let word = (x * 8_388_608.).round().clamp(-8_388_607., 8_388_607.) as i32;
                wav.extend_from_slice(&word.to_le_bytes()[..3]);
            }
        }
        fs::write(dir.path().join("in.wav"), wav).unwrap();
        let score = json!({
            "version":1,"title":"Fx","bpm":bpm,"beats":bpm / 30.,"seed":1,
            "layers":[{"id":"tape","voice":"audio","gain":GAIN,"pan":0,"tone":0.5,
                       "space":0,"mute":false,"notes":[],"automation":[]}]
        });
        fs::write(dir.path().join("p"), score.to_string()).unwrap();
        let asset = cli(dir.path(), &["audio", "import", "p", "in.wav"]);
        let add = json!([{"op":"clip","layer":"tape","change":{"action":"add","clip":{
            "source":asset["source"],"converted":asset["converted"],
            "start":0,"to":signal.len() as f64 / RATE as f64}}}]);
        cli(dir.path(), &["edit", "p", &add.to_string()]);
        let score = serde_json::from_slice(&fs::read(dir.path().join("p")).unwrap()).unwrap();
        Self { dir, score }
    }

    /// The stem with these lanes and layer or clip fields. A `color` lane at
    /// zero is always present: it changes no sample, and it gives a dry clip
    /// the same tail as a treated one, so whole stems compare.
    fn words(&self, lanes: &[Value], fields: &[(&str, Value)]) -> Words {
        let mut score = self.score.clone();
        let mut lanes = lanes.to_vec();
        if !lanes.iter().any(|l| l["param"] == "color") {
            lanes.push(lane("color", &[(0., 0.)]));
        }
        let layer = &mut score["layers"][0];
        layer["lanes"] = Value::Array(lanes);
        for (field, value) in fields {
            match *field {
                "clip_gain" => layer["clips"][0]["gain"] = value.clone(),
                _ => layer[*field] = value.clone(),
            }
        }
        render(self.dir.path(), &score, &["tape"]).remove(0)
    }

    fn print(&self, lanes: &[Value], fields: &[(&str, Value)]) -> Signal {
        full_scale(&self.words(lanes, fields))
    }

    fn one(&self, param: &str, amount: f64) -> Signal {
        self.print(&[lane(param, &[(0., amount)])], &[])
    }
}

fn full_scale(words: &[[i32; 2]]) -> Signal {
    words
        .iter()
        .map(|f| f.map(|w| f64::from(w) * LSB))
        .collect()
}

/// Each value holds until the next point.
fn lane(param: &str, points: &[(f64, f64)]) -> Value {
    let last = points.len() - 1;
    let points: Vec<Value> = points
        .iter()
        .enumerate()
        .map(|(i, &(beat, value))| {
            if i == last {
                json!({"beat":beat,"value":value})
            } else {
                json!({"beat":beat,"value":value,"curve":"hold"})
            }
        })
        .collect();
    json!({"param":param,"points":points})
}

fn sine(hz: f64, amp: f64, frames: usize) -> Signal {
    (0..frames)
        .map(|i| [amp * (TAU * hz * i as f64 / RATE as f64).sin(); 2])
        .collect()
}

/// Uniform noise, independent left and right.
fn noise(amp: f64, frames: usize) -> Signal {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        amp * (2. * (seed >> 11) as f64 / (1u64 << 53) as f64 - 1.)
    };
    (0..frames).map(|_| [next(), next()]).collect()
}

fn channel(signal: &[[f64; 2]], ch: usize) -> Vec<f64> {
    signal.iter().map(|f| f[ch]).collect()
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

fn distance(a: &[[f64; 2]], b: &[[f64; 2]]) -> f64 {
    let d: Vec<f64> = a
        .iter()
        .zip(b)
        .flat_map(|(a, b)| [a[0] - b[0], a[1] - b[1]])
        .collect();
    rms(&d)
}

fn peak(x: &[[f64; 2]]) -> f64 {
    x.iter().flatten().fold(0., |p, v| p.max(v.abs()))
}

fn step(x: &[f64]) -> f64 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f64::max)
}

const DISTORTIONS: [&str; 3] = ["crush", "fold", "hard_clip"];
const VOICES: [&str; 12] = [
    "kick", "bass", "snare", "hat", "pad", "pluck", "lead", "poly", "round", "velvet", "thump",
    "rim",
];

/// One short note on every synthesis voice (`tick` is used by the echo test).
fn band() -> (tempfile::TempDir, Value) {
    let layers: Vec<Value> = VOICES
        .iter()
        .map(|v| {
            json!({"id":v,"voice":v,"gain":0.05,"pan":0,"tone":0.5,"space":0,"mute":false,
                   "notes":[{"beat":0,"len":1,"key":48,"vel":127}],"automation":[]})
        })
        .collect();
    let score = json!({"version":1,"title":"Band","bpm":120,"beats":2,"seed":3,"layers":layers});
    (tempfile::tempdir().unwrap(), score)
}

fn with_lanes(score: &Value, lanes: &[Value]) -> Value {
    let mut score = score.clone();
    for layer in score["layers"].as_array_mut().unwrap() {
        layer["lanes"] = Value::Array(lanes.to_vec());
    }
    score
}

// ---- E1: crush, fold, hard_clip -----------------------------------------

#[test]
fn e1_a_dry_clip_prints_its_input() {
    // Every measurement below leans on this.
    let input = noise(0.9, N);
    let out = Rig::new(&input).print(&[], &[]);
    assert!(
        out[..N]
            .iter()
            .zip(&input)
            .all(|(a, b)| { (a[0] - b[0]).abs() <= LSB && (a[1] - b[1]).abs() <= LSB })
    );
}

#[test]
fn e1_zero_changes_no_sample_on_any_voice() {
    let (dir, score) = band();
    let plain = render(dir.path(), &score, &VOICES);
    let lanes: Vec<Value> = DISTORTIONS.map(|p| lane(p, &[(0., 0.)])).to_vec();
    assert!(plain == render(dir.path(), &with_lanes(&score, &lanes), &VOICES));
    let rig = Rig::new(&noise(0.9, N));
    let dry = rig.words(&[], &[]);
    for param in DISTORTIONS {
        assert!(
            dry == rig.words(&[lane(param, &[(0., 0.)])], &[]),
            "{param}"
        );
    }
}

#[test]
fn e1_every_voice_hears_each_effect() {
    let (dir, score) = band();
    let plain = render(dir.path(), &score, &VOICES);
    for param in DISTORTIONS {
        let treated = render(
            dir.path(),
            &with_lanes(&score, &[lane(param, &[(0., 0.8)])]),
            &VOICES,
        );
        for ((voice, dry), wet) in VOICES.iter().zip(&plain).zip(&treated) {
            assert!(wet.iter().any(|f| *f != [0; 2]), "{param} silenced {voice}");
            assert!(dry != wet, "{param} unheard on {voice}");
        }
    }
}

#[test]
fn e1_an_amount_that_returns_to_zero_returns_the_input() {
    let rig = Rig::new(&sine(330., 0.8, N));
    let dry = rig.words(&[], &[]);
    for param in DISTORTIONS {
        let hold = rig.words(&[lane(param, &[(0., 0.), (1., 0.8), (2., 0.)])], &[]);
        assert!(dry[..BEAT] == hold[..BEAT], "{param}: before");
        // 4 ms of control smoothing, then a little for a held sample.
        assert!(
            dry[2 * BEAT + 256..] == hold[2 * BEAT + 256..],
            "{param}: after"
        );
        assert!(
            dry[BEAT + 256..2 * BEAT] != hold[BEAT + 256..2 * BEAT],
            "{param}: during"
        );
        // Slopes down to zero and up again.
        let ramp = json!({"param":param,"points":[
            {"beat":0,"value":1},{"beat":1,"value":0,"curve":"hold"},
            {"beat":2,"value":0},{"beat":3,"value":1}]});
        let ramp = rig.words(&[ramp], &[]);
        assert!(
            dry[BEAT + 256..2 * BEAT] == ramp[BEAT + 256..2 * BEAT],
            "{param}: ramp"
        );
        assert!(dry[..BEAT] != ramp[..BEAT], "{param}: ramp unheard");
        assert!(peak(&full_scale(&ramp)) <= 1. + LSB, "{param}");
    }
}

#[test]
fn e1_strength_grows_smoothly_with_the_amount() {
    let rig = Rig::new(&sine(200., 0.7, N));
    let dry = rig.print(&[], &[]);
    for param in DISTORTIONS {
        let amounts = [0.001, 0.1, 0.25, 0.5, 0.75, 1.];
        let prints: Vec<Signal> = amounts.iter().map(|&a| rig.one(param, a)).collect();
        let error: Vec<f64> = prints.iter().map(|p| distance(p, &dry)).collect();
        // -40 dB against the signal: barely there.
        assert!(error[0] < 0.005, "{param}: {error:?}");
        assert!(error[5] > 0.05, "{param}: {error:?}");
        if param == "fold" {
            // A folder's difference from its input need not be monotonic;
            // its overtones are. Brightness: size of the slope.
            let bright = |s: &[[f64; 2]]| {
                let x = channel(&s[..N], 0);
                let d: Vec<f64> = x.windows(2).map(|w| w[1] - w[0]).collect();
                rms(&d) / rms(&x)
            };
            let b: Vec<f64> = prints.iter().map(|p| bright(p)).collect();
            assert!(b.windows(2).all(|w| w[1] >= w[0] * 0.98), "{b:?}");
            assert!(b[5] > 1.5 * bright(&dry) && b[5] > b[3], "{b:?}");
        } else {
            assert!(
                error.windows(2).all(|w| w[1] >= w[0] - 1e-4),
                "{param}: {error:?}"
            );
            assert!(
                error[5] > error[3] && error[3] > error[1],
                "{param}: {error:?}"
            );
        }
        // One hundredth of the control never jumps far. Crush's held samples
        // drift in phase, so only the two smooth shapers are held to this.
        if param != "crush" {
            for a in [0., 0.19, 0.49, 0.74, 0.99] {
                let near = distance(&rig.one(param, a), &rig.one(param, a + 0.01));
                assert!(near < 0.12, "{param} at {a}: {near}");
            }
        }
    }
}

/// Frames per change of value: how long a sample is held on average.
fn held(x: &[f64]) -> f64 {
    let changes = x.windows(2).filter(|w| w[0] != w[1]).count();
    x.len() as f64 / changes.max(1) as f64
}

#[test]
fn e1_crush_at_one_is_about_four_bits_at_a_sixteenth_of_the_rate() {
    let rig = Rig::new(&noise(0.999, N));
    let out = rig.one("crush", 1.);
    let x = channel(&out[..N], 0);
    let mut levels: Vec<i64> = x.iter().map(|v| (v / LSB / 4.).round() as i64).collect();
    levels.sort_unstable();
    levels.dedup();
    // 3.6 to 4.6 bits over -1..1.
    assert!((12..=24).contains(&levels.len()), "{} levels", levels.len());
    // Two holds in a row land on the same level now and then.
    assert!((13.0..=21.0).contains(&held(&x)), "held {}", held(&x));
    assert!(rms(&x) > 0.3);
    // Halfway, the rate has already come down.
    let half = channel(&rig.one("crush", 0.5)[..N], 0);
    assert!(
        held(&half) > 1.3 && held(&half) < held(&x),
        "{}",
        held(&half)
    );
}

#[test]
fn e1_crush_holds_left_and_right_together() {
    let rig = Rig::new(&noise(0.999, N));
    for amount in [0.6, 1.] {
        let out = rig.one("crush", amount);
        let (mut left, mut both) = (0, 0);
        for w in out[..N].windows(2) {
            if w[0][0] != w[1][0] {
                left += 1;
                both += usize::from(w[0][1] != w[1][1]);
            }
        }
        assert!(held(&channel(&out[..N], 0)) > 1.5, "no hold at {amount}");
        // A shared moment can still repeat a level on one side.
        assert!(
            both as f64 > 0.75 * left as f64,
            "{amount}: {both} of {left}"
        );
    }
}

#[test]
fn e1_crush_turns_silence_into_silence() {
    let silent = Rig::new(&vec![[0.; 2]; N]);
    for amount in [0.001, 0.3, 0.5, 0.999, 1.] {
        let out = silent.words(&[lane("crush", &[(0., amount)])], &[]);
        assert!(out.iter().all(|f| *f == [0; 2]), "hum at {amount}");
    }
    // A tail that dies away inside the clip, well below any step.
    let mut tail = noise(0.9, N);
    for (i, f) in tail.iter_mut().enumerate() {
        let g = (-(i as f64) / 2400.).exp();
        *f = f.map(|x| x * g);
    }
    let rig = Rig::new(&tail);
    for amount in [0.8, 1.] {
        let out = rig.words(&[lane("crush", &[(0., amount)])], &[]);
        assert!(out[..2400].iter().any(|f| *f != [0; 2]));
        assert!(out[BEAT..].iter().all(|f| *f == [0; 2]), "{amount}");
    }
}

#[test]
fn e1_fold_and_hard_clip_are_odd_and_leave_no_dc() {
    let input = sine(375., 0.9, N);
    let negated: Signal = input.iter().map(|f| f.map(|x| -x)).collect();
    let (up, down) = (Rig::new(&input), Rig::new(&negated));
    for param in ["fold", "hard_clip"] {
        for amount in [0.3, 0.7, 1.] {
            let (a, b) = (up.one(param, amount), down.one(param, amount));
            assert!(
                a.iter()
                    .zip(&b)
                    .all(|(a, b)| (a[0] + b[0]).abs() <= 2. * LSB),
                "{param} {amount}"
            );
            let x = channel(&a[..N], 0);
            let mean = x.iter().sum::<f64>() / x.len() as f64;
            assert!(mean.abs() < 1e-4 && rms(&x) > 0.1, "{param}: {mean}");
        }
    }
}

#[test]
fn e1_fold_and_hard_clip_never_pass_full_scale() {
    // Clip gain 4 sends peaks of almost four into the effects.
    let rig = Rig::new(&noise(0.999, N));
    let loud = [("clip_gain", json!(4))];
    assert!(peak(&rig.print(&[], &loud)) > 3.5);
    for param in ["fold", "hard_clip"] {
        for amount in [0.001, 0.2, 0.5, 1.] {
            let out = rig.print(&[lane(param, &[(0., amount)])], &loud);
            assert!(peak(&out) <= 1. + LSB, "{param} {amount}: {}", peak(&out));
            assert!(rms(&channel(&out[..N], 0)) > 0.1, "{param} {amount}");
        }
    }
}

/// The largest fall of the output while a sine input climbs from its trough
/// to its crest, after the first cycle.
fn falls(out: &[[f64; 2]], hz: f64) -> f64 {
    let period = RATE as f64 / hz;
    let start = (period * 4.75) as usize;
    let end = (period * 5.25) as usize;
    out[start..end]
        .windows(2)
        .map(|w| w[0][0] - w[1][0])
        .fold(0., f64::max)
}

#[test]
fn e1_fold_turns_back_where_hard_clip_cuts_flat() {
    let rig = Rig::new(&sine(50., 0.9, N));
    let fold = rig.one("fold", 1.);
    let clip = rig.one("hard_clip", 1.);
    assert!(falls(&clip, 50.) <= 2. * LSB);
    assert!(falls(&fold, 50.) > 1e-3, "fold never turns back");
    let flat = |s: &[[f64; 2]]| {
        let top = 0.999 * peak(s);
        s[..N].iter().filter(|f| f[0].abs() > top).count() as f64 / N as f64
    };
    // 24 dB over a 0.9 sine: all but the crossings sit on the ceiling.
    assert!(flat(&clip) > 0.85, "{}", flat(&clip));
    assert!(flat(&fold) < 0.3, "{}", flat(&fold));
    assert!((peak(&clip) - 1.).abs() <= 2. * LSB, "{}", peak(&clip));
    // Past full scale already: it comes back down instead of sitting there.
    let loud = rig.print(&[lane("fold", &[(0., 0.5)])], &[("clip_gain", json!(2))]);
    assert!(falls(&loud, 50.) > 1e-3 && flat(&loud) < 0.4);
}

#[test]
fn e1_hard_clip_drives_up_to_about_24_db() {
    let rig = Rig::new(&sine(375., 0.01, N));
    let gain = |amount: f64| {
        let out = rig.one("hard_clip", amount);
        20. * (rms(&channel(&out[..N], 0)) / (0.01 / 2f64.sqrt())).log10()
    };
    let drive: Vec<f64> = [0.25, 0.5, 0.75, 1.].map(gain).to_vec();
    assert!(
        drive[0] > 1. && drive.windows(2).all(|w| w[1] > w[0] + 1.),
        "{drive:?}"
    );
    assert!((22.0..=26.0).contains(&drive[3]), "{drive:?}");
}

/// What is left of a steady 200 Hz tone after its fundamental, as a share
/// of the whole.
fn distortion(out: &[[f64; 2]]) -> f64 {
    let x = channel(&out[4800..4800 + BEAT], 0);
    let part = |wave: fn(f64) -> f64| {
        let turn = |i: usize| wave(TAU * 200. * i as f64 / RATE as f64);
        x.iter().enumerate().map(|(i, v)| v * turn(i)).sum::<f64>() / x.len() as f64
    };
    let fundamental = 2. * (part(f64::sin).powi(2) + part(f64::cos).powi(2));
    let whole = rms(&x).powi(2);
    ((whole - fundamental).max(0.) / whole).sqrt()
}

#[test]
fn e1_the_range_is_useful_on_loud_and_quiet_material() {
    // -3 dBFS: a tenth is heard, gently.
    let loud = Rig::new(&sine(200., 0.708, N));
    for param in DISTORTIONS {
        let d = distortion(&loud.one(param, 0.1));
        assert!((0.005..0.06).contains(&d), "{param}: {d}");
    }
    // -12 dBFS: the middle of the range already colours.
    let quiet = Rig::new(&sine(200., 0.251, N));
    for param in DISTORTIONS {
        let d = [0.25, 0.5, 0.75, 1.].map(|a| distortion(&quiet.one(param, a)));
        assert!(d[1] > 0.02, "{param}: {d:?}");
        assert!(d.windows(2).all(|w| w[1] > w[0] - 1e-3), "{param}: {d:?}");
    }
}

#[test]
fn e1_each_channel_is_treated_on_its_own() {
    let stereo = noise(0.8, N);
    let left: Signal = stereo.iter().map(|f| [f[0], 0.]).collect();
    let (stereo, left) = (Rig::new(&stereo), Rig::new(&left));
    let mono = Rig::mono(&channel(&noise(0.8, N), 0));
    for param in DISTORTIONS {
        let both = stereo.one(param, 0.8);
        let one = left.one(param, 0.8);
        assert!(channel(&both, 0) == channel(&one, 0), "{param}");
        assert!(one.iter().all(|f| f[1] == 0.), "{param}");
        assert!(channel(&both, 0) != channel(&both, 1), "{param}");
        let same = mono.one(param, 0.8);
        assert!(same.iter().all(|f| f[0] == f[1]), "{param}");
        assert!(distance(&same, &mono.print(&[], &[])) > 0.01, "{param}");
    }
}

/// Render once with `first`, feed that stem to a second project with
/// `second`, and compare with both at once. Holds only in that order.
fn composes(input: &[[f64; 2]], first: &[Value], second: &[Value], fields: &[(&str, Value)]) {
    let rig = Rig::new(input);
    let before = rig.print(first, &[]);
    // Full scale at most, so the middle stem can be fed back in.
    assert!(peak(&before) <= 1. + LSB);
    let after = Rig::new(&before[..N]).print(second, fields);
    let mut all = first.to_vec();
    all.extend_from_slice(second);
    let together = rig.print(&all, fields);
    // Rounding the middle stem to 24 bits can tip a quantiser now and then.
    let error = distance(&after[..N], &together[..N]);
    assert!(error < 0.004, "{second:?} after {first:?}: {error}");
    // Order matters here: the second stage is far from doing nothing.
    assert!(distance(&before[..N], &together[..N]) > 0.02, "{second:?}");
}

#[test]
fn e1_the_three_run_crush_then_fold_then_hard_clip() {
    let input = sine(110., 0.9, N);
    let crush = lane("crush", &[(0., 0.9)]);
    let fold = lane("fold", &[(0., 0.8)]);
    let clip = lane("hard_clip", &[(0., 0.4)]);
    let one = std::slice::from_ref;
    composes(&input, one(&crush), one(&fold), &[]);
    composes(&input, one(&fold), one(&clip), &[]);
    composes(&input, one(&crush), one(&clip), &[]);
}

#[test]
fn e1_they_follow_color_and_the_sends() {
    let input = sine(110., 0.8, N);
    let first = [
        lane("delay_send", &[(0., 0.5)]),
        lane("delay_ms", &[(0., 37.)]),
        lane("eq_db", &[(0., 3.)]),
        lane("color", &[(0., 1.)]),
    ];
    for param in DISTORTIONS {
        composes(&input, &first, &[lane(param, &[(0., 0.9)])], &[]);
    }
}

#[test]
fn e1_they_come_before_width() {
    // Left and right differ, so folding the sum is not summing the folds.
    let input: Signal = sine(110., 0.9, N)
        .iter()
        .zip(sine(170., 0.9, N))
        .map(|(a, b)| [a[0], b[0]])
        .collect();
    let rig = Rig::new(&input);
    for param in DISTORTIONS {
        let amount = [lane(param, &[(0., 0.9)])];
        let treated = rig.print(&amount, &[]);
        let narrow = rig.print(&amount, &[("width", json!(0))]);
        let mid: Signal = treated.iter().map(|f| [0.5 * (f[0] + f[1]); 2]).collect();
        assert!(distance(&treated, &rig.print(&[], &[])) > 0.02, "{param}");
        assert!(distance(&narrow, &mid) < 1e-3, "{param}");
        assert!(rms(&channel(&narrow[..N], 0)) > 0.1, "{param}");
    }
}

#[test]
fn e1_fast_automation_stays_finite_and_bounded() {
    let rig = Rig::new(&noise(0.999, N));
    // Every 10 ms, each on its own beat of the pattern.
    let jumps = |param: &str, step: usize| {
        let points: Vec<(f64, f64)> = (0..200)
            .map(|i| (i as f64 * 0.02, [0., 1., 0.5, 0.001, 0.999][(i * step) % 5]))
            .collect();
        lane(param, &points)
    };
    let lanes = [jumps("crush", 1), jumps("fold", 2), jumps("hard_clip", 3)];
    let out = rig.print(&lanes, &[("clip_gain", json!(4))]);
    // All three can be at zero together, when the input passes as it is.
    assert!(peak(&out) <= 4. + LSB);
    assert!(rms(&channel(&out[..N], 0)) > 0.1);
    assert!(out != rig.print(&[], &[("clip_gain", json!(4))]));
}

// ---- E2: delay_sync_beats -----------------------------------------------

/// A single mono hit at frame `HIT`.
const HIT: usize = 100;

fn hit(left: f64, right: f64) -> Signal {
    let mut x = vec![[0.; 2]; N];
    x[HIT] = [left, right];
    x
}

/// An echo-only listener: send wide open, filter wide open.
fn echoes(more: &[Value]) -> Vec<Value> {
    let mut lanes = vec![
        lane("delay_send", &[(0., 1.)]),
        lane("delay_hz", &[(0., 18000.)]),
    ];
    lanes.extend_from_slice(more);
    lanes
}

fn feedback(x: f64) -> Value {
    lane("delay_feedback", &[(0., x)])
}

fn sync(beats: f64) -> Value {
    lane("delay_sync_beats", &[(0., beats)])
}

fn ms(x: f64) -> Value {
    lane("delay_ms", &[(0., x)])
}

/// Where the first echo starts, in frames after the hit.
fn first_echo(out: &[[i32; 2]]) -> usize {
    out.iter()
        .skip(HIT + 2)
        .position(|f| *f != [0; 2])
        .expect("no echo")
        + 2
}

#[test]
fn e2_a_synced_time_sounds_as_the_same_delay_ms() {
    // bpm, beats, the same time in milliseconds after the 10..1500 limit.
    for (bpm, beats, same) in [
        (120., 0.5, 250.),
        (100., 0.75, 450.),
        (150., 1., 400.),
        (64., 1.5, 1406.25),
        (192., 0.25, 78.125),
        (40., 1., 1500.),
        (60., 4., 1500.),
        // Beats with no exact binary form land on whole frames all the same.
        (40., 0.3, 450.),
        (75., 0.3, 240.),
        (48., 0.78, 975.),
        (80., 0.6, 450.),
        (120., 0.001, 10.),
        (200., 0.01, 10.),
    ] {
        let rig = Rig::with(&hit(0.9, -0.6), 2, bpm);
        let synced = rig.words(&echoes(&[sync(beats), feedback(0.6)]), &[]);
        let plain = rig.words(&echoes(&[ms(same), feedback(0.6)]), &[]);
        let frames = (same * 48.) as usize;
        assert_eq!(first_echo(&plain), frames, "{bpm} {beats}");
        assert!(
            synced == plain,
            "{beats} beats at {bpm} BPM is not {same} ms"
        );
    }
}

#[test]
fn e2_a_time_that_is_no_whole_number_of_frames_matches_too() {
    let rig = Rig::with(&noise(0.5, N), 2, 90.);
    let synced = rig.print(&echoes(&[sync(1.)]), &[]);
    let plain = rig.print(&echoes(&[ms(2000. / 3.)]), &[]);
    // Either rounding of two thirds of a second.
    assert!(
        synced
            .iter()
            .zip(&plain)
            .all(|(a, b)| (a[0] - b[0]).abs() <= 8. * LSB && (a[1] - b[1]).abs() <= 8. * LSB)
    );
}

#[test]
fn e2_delay_ms_is_ignored_while_synced_and_rules_at_zero() {
    let rig = Rig::new(&noise(0.5, N));
    let synced = rig.words(&echoes(&[sync(0.5)]), &[]);
    assert!(synced != rig.words(&echoes(&[]), &[]));
    for other in [
        ms(10.),
        ms(1500.),
        lane("delay_ms", &[(0., 10.), (1., 900.)]),
    ] {
        assert!(synced == rig.words(&echoes(&[other, sync(0.5)]), &[]));
    }
    for base in [echoes(&[]), echoes(&[ms(123.)])] {
        let mut off = base.clone();
        off.push(sync(0.));
        assert!(rig.words(&base, &[]) == rig.words(&off, &[]));
    }
}

#[test]
fn e2_a_synth_voice_syncs_too() {
    let (dir, score) = band();
    let print = |time: Value| render(dir.path(), &with_lanes(&score, &echoes(&[time])), &VOICES);
    let synced = print(sync(0.5));
    assert!(synced == print(ms(250.)));
    assert!(synced != print(sync(0.)));
}

#[test]
fn e2_a_tempo_map_leaves_the_base_tempo_in_charge() {
    for curve in ["step", "ramp"] {
        let mut rig = Rig::with(&hit(0.9, 0.9), 2, 120.);
        let mut map = vec![
            json!({"beat":0,"bpm":120,"curve":curve}),
            json!({"beat":2,"bpm":60}),
        ];
        if curve == "step" {
            map.insert(1, json!({"beat":0.5,"bpm":200}));
        }
        rig.score["tempo_map"] = Value::Array(map);
        let out = rig.words(&echoes(&[sync(0.5), feedback(0.6)]), &[]);
        assert_eq!(first_echo(&out), 12000, "{curve}");
        // The second repeat, well into the changed tempo, is as far again.
        assert!(out[HIT + 24000] != [0; 2], "{curve}");
        assert!(out[HIT + 12400..HIT + 24000].iter().all(|f| *f == [0; 2]));
    }
}

#[test]
fn e2_changes_of_time_cross_fade() {
    let rig = Rig::new(&sine(100., 0.8, N));
    let dry_step = step(&channel(&rig.print(&[], &[])[..N], 0));
    // 125 ms is half a cycle of the tone away from 250: a jump would show.
    let flat = |time: Value| rig.print(&echoes(&[time, feedback(0.)]), &[]);
    let (long, short) = (flat(ms(250.)), flat(ms(125.)));
    let at_one = |param: &str, a: f64, b: f64| lane(param, &[(0., a), (2.01, b)]);
    let changes = [
        // value to value, synced to not, and not to synced.
        vec![at_one("delay_sync_beats", 0.5, 0.25), ms(700.)],
        vec![at_one("delay_sync_beats", 0.5, 0.), ms(125.)],
        vec![at_one("delay_sync_beats", 0., 0.25), ms(250.)],
    ];
    for mut change in changes {
        let what = format!("{change:?}");
        change.push(feedback(0.));
        let out = rig.print(&echoes(&change), &[]);
        let change_at = (2.01 * BEAT as f64) as usize;
        assert!(out[..change_at] == long[..change_at], "{what}: before");
        // Smoothing, at most a few 20 ms fades, and the filter settling.
        let after = change_at + 6000;
        assert!(
            distance(&out[after..N], &short[after..N]) <= 2. * LSB,
            "{what}: after"
        );
        let jump = step(&channel(&out[change_at - 100..after], 0));
        assert!(jump < 3. * dry_step, "{what}: {jump} against {dry_step}");
    }
}

#[test]
fn e2_a_step_up_from_zero_goes_straight_to_the_new_time() {
    // Not by way of the shortest time: one 20 ms fade and it has arrived.
    let rig = Rig::new(&noise(0.5, N));
    let change = lane("delay_sync_beats", &[(0., 0.), (2., 0.25)]);
    let out = rig.print(&echoes(&[change, ms(250.), feedback(0.)]), &[]);
    let new = rig.print(&echoes(&[ms(125.), feedback(0.)]), &[]);
    let arrived = 2 * BEAT + 960 + 60;
    assert!(distance(&out[arrived..N], &new[arrived..N]) <= 2. * LSB);
}

#[test]
fn e2_wild_automation_reads_nothing_stale() {
    // One hit, no repeats: after the whole line has gone by, only silence.
    let rig = Rig::new(&hit(0.9, 0.9));
    let points: Vec<(f64, f64)> = (0..190)
        .map(|i| (i as f64 * 0.021, [0., 4., 0.001, 1., 0.02, 3.][i % 6]))
        .collect();
    let wild = lane("delay_sync_beats", &points);
    let out = rig.words(&echoes(&[wild.clone(), feedback(0.)]), &[]);
    assert!(out[HIT + 2..].iter().any(|f| *f != [0; 2]));
    assert!(out[HIT + 72_000 + 2_000..].iter().all(|f| *f == [0; 2]));
    let busy = Rig::new(&noise(0.999, N));
    let moving = lane("delay_ms", &[(0., 10.), (1., 1500.), (2., 10.)]);
    let lanes = echoes(&[wild, moving, feedback(0.85)]);
    let out = busy.print(&lanes, &[]);
    assert!(peak(&out) < 1. + 0.34 / (1. - 0.85));
    assert!(rms(&channel(&out[..N], 0)) > 0.1);
}

// ---- E3: ping_pong -------------------------------------------------------

/// Delay of the hit tests: 100 ms.
const D: usize = 4800;
const FEEDBACK: f64 = 0.6;

fn pong(amount: f64) -> Vec<Value> {
    echoes(&[
        ms(100.),
        feedback(FEEDBACK),
        lane("ping_pong", &[(0., amount)]),
    ])
}

/// Echo `n` (from 1) as the sum of each channel over its window. The delay's
/// low-pass spreads an echo over a few samples but keeps their sum.
fn echo(out: &[[f64; 2]], n: usize) -> [f64; 2] {
    let at = HIT + n * D;
    out[at - 10..at + 400]
        .iter()
        .fold([0.; 2], |s, f| [s[0] + f[0], s[1] + f[1]])
}

fn energy(out: &[[f64; 2]]) -> f64 {
    out[HIT + D / 2..].iter().flatten().map(|x| x * x).sum()
}

#[test]
fn e3_zero_is_todays_delay() {
    let rig = Rig::new(&noise(0.8, N));
    let today = echoes(&[ms(130.), feedback(0.7)]);
    let mut zero = today.clone();
    zero.push(lane("ping_pong", &[(0., 0.)]));
    assert!(rig.words(&today, &[]) == rig.words(&zero, &[]));
    // With no delay to steer, even a full amount changes nothing.
    let room = [lane("room_send", &[(0., 0.7)])];
    let both = [room[0].clone(), lane("ping_pong", &[(0., 1.)])];
    assert!(rig.words(&room, &[]) == rig.words(&both, &[]));
}

#[test]
fn dry_and_the_return_levels_move_only_their_own_part() {
    let rig = Rig::new(&hit(0.5, 0.5));
    let one = |param: &str, value: f64| lane(param, &[(0., value)]);
    let sends = [
        ms(130.),
        feedback(0.),
        one("delay_send", 1.),
        one("room_send", 0.5),
    ];
    let with = |more: &[Value]| [&sends[..], more].concat();
    let today = rig.print(&sends, &[]);
    let ones = [
        one("dry", 1.),
        one("delay_level", 1.),
        one("room_level", 1.),
    ];
    assert!(rig.words(&sends, &[]) == rig.words(&with(&ones), &[]));
    // Without the sound itself, what the sends bring back is left as it was.
    let far = rig.print(&with(&[one("dry", 0.)]), &[]);
    let half = rig.print(&with(&[one("dry", 0.5)]), &[]);
    assert!(today[HIT][0] > 0.2 && far[HIT][0].abs() < 4. * LSB);
    assert!((half[HIT][0] / today[HIT][0] - 0.5).abs() < 0.01);
    let after = HIT + 200..today.len();
    for i in after.clone() {
        assert!((far[i][0] - today[i][0]).abs() < 0.002, "{i}");
    }
    let energy = |out: &[[f64; 2]]| {
        out[after.clone()]
            .iter()
            .flatten()
            .map(|x| x * x)
            .sum::<f64>()
    };
    let alone = |param: &str, level: &str| {
        let lanes = |v: f64| {
            [
                ms(130.),
                feedback(0.),
                one("dry", 0.),
                one(param, 1.),
                one(level, v),
            ]
        };
        let (one, three) = (rig.print(&lanes(1.), &[]), rig.print(&lanes(3.), &[]));
        assert!(energy(&one) > 0., "{param}");
        let ratio = (energy(&three) / energy(&one)).sqrt();
        assert!((ratio - 3.).abs() < 0.02, "{level}: {ratio}");
        assert!(energy(&rig.print(&lanes(0.), &[])) < 1e-9, "{level}");
    };
    alone("delay_send", "delay_level");
    alone("room_send", "room_level");
    // A level for one leaves the other alone.
    let room = [one("dry", 0.), one("room_send", 1.)];
    let both = [&room[..], &[one("delay_level", 4.)]].concat();
    assert!(rig.words(&room, &[]) == rig.words(&both, &[]));
}

#[test]
fn e3_a_mono_hit_echoes_left_right_left_right() {
    let stereo = Rig::new(&hit(0.9, 0.9));
    let mono = Rig::mono(&channel(&hit(0.9, 0.9), 0));
    for rig in [stereo, mono] {
        let out = rig.print(&pong(1.), &[]);
        let mut last = 0.;
        for n in 1..=5 {
            let (side, other) = ((n + 1) % 2, n % 2);
            let e = echo(&out, n);
            assert!(e[side] > 0.01, "echo {n}: {e:?}");
            assert!(e[other].abs() < 4. * LSB, "echo {n} on both sides: {e:?}");
            if n > 1 {
                assert!((e[side] / last - FEEDBACK).abs() < 0.01, "echo {n}");
            }
            last = e[side];
        }
        // The dry hit stays in the middle.
        assert_eq!(out[HIT][0], out[HIT][1]);
    }
}

#[test]
fn e3_it_alternates_at_a_synced_time_and_on_a_synth() {
    let rig = Rig::new(&hit(0.9, 0.9));
    let out = rig.print(
        &echoes(&[
            sync(0.2),
            feedback(FEEDBACK),
            lane("ping_pong", &[(0., 1.)]),
        ]),
        &[],
    );
    for n in 1..=4 {
        let e = echo(&out, n);
        assert!(
            e[(n + 1) % 2] > 0.01 && e[n % 2].abs() < 4. * LSB,
            "{n}: {e:?}"
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let score = json!({"version":1,"title":"Tick","bpm":120,"beats":2,"seed":3,"layers":[
        {"id":"tick","voice":"tick","gain":0.2,"pan":0,"tone":0.5,"space":0,"mute":false,
         "notes":[{"beat":0,"len":0.1,"key":60,"vel":127}],"automation":[]}]});
    let print = |send: f64| {
        let lanes = [
            lane("delay_send", &[(0., send)]),
            lane("delay_ms", &[(0., 500.)]),
            lane("delay_feedback", &[(0., 0.6)]),
            lane("ping_pong", &[(0., 1.)]),
        ];
        render(dir.path(), &with_lanes(&score, &lanes), &["tick"]).remove(0)
    };
    let (wet, dry) = (print(1.), print(0.));
    let side = |n: usize, ch: usize| {
        let x: Vec<f64> = (n * 24000..n * 24000 + 4800)
            .map(|i| f64::from(wet[i][ch] - dry[i][ch]))
            .collect();
        rms(&x)
    };
    for n in 1..=4 {
        let (on, off) = (side(n, (n + 1) % 2), side(n, n % 2));
        assert!(on > 100. && off < 0.1 * on, "echo {n}: {on} {off}");
    }
}

#[test]
fn e3_at_one_the_left_is_fed_the_mono_sum() {
    let (left, right) = (Rig::new(&hit(0.9, 0.)), Rig::new(&hit(0., 0.9)));
    let (a, b) = (left.words(&pong(1.), &[]), right.words(&pong(1.), &[]));
    // Past the dry hit, a hit on either side makes the same echoes.
    assert!(a[HIT + 1..] == b[HIT + 1..]);
    let a = full_scale(&a);
    assert!(echo(&a, 1)[0] > 0.01 && echo(&a, 1)[1].abs() < 4. * LSB);
    assert!(echo(&a, 2)[1] > 0.01 && echo(&a, 2)[0].abs() < 4. * LSB);
    // Opposite sides cancel in the sum.
    let out = Rig::new(&hit(0.9, -0.9)).words(&pong(1.), &[]);
    assert!(out[HIT] != [0; 2]);
    assert!(out[HIT + 1..].iter().all(|f| *f == [0; 2]));
}

#[test]
fn e3_between_it_blends_the_inputs_without_swapping_sides() {
    let mono = Rig::new(&hit(0.9, 0.9));
    let left = Rig::new(&hit(0.9, 0.));
    let mut lean = 1.;
    for amount in [0.25, 0.5, 0.75] {
        let out = mono.print(&pong(amount), &[]);
        let (first, second) = (echo(&out, 1), echo(&out, 2));
        // The left leads, then the right: a mono hit does move.
        assert!(
            first[1] > 1e-3 && first[0] > 1.05 * first[1],
            "{amount}: {first:?}"
        );
        assert!(
            second[0] > 1e-3 && second[1] > 1.05 * second[0],
            "{amount}: {second:?}"
        );
        assert!(first[1] / first[0] < lean - 0.05, "{amount}: {first:?}");
        lean = first[1] / first[0];
        // A hit on the left alone never starts on the right.
        let out = left.print(&pong(amount), &[]);
        assert!(echo(&out, 1)[0] > 0.01, "{amount}");
        assert!(echo(&out, 1)[1].abs() < 4. * LSB, "{amount}");
        assert!(echo(&out, 2)[1] > 0.01, "{amount}");
    }
}

#[test]
fn e3_echo_energy_stays_in_todays_range() {
    let rig = Rig::new(&hit(0.9, 0.9));
    let today = energy(&rig.print(&pong(0.), &[]));
    assert!(today > 0.01);
    for amount in [0.001, 0.25, 0.5, 0.75, 1.] {
        let ratio = 10. * (energy(&rig.print(&pong(amount), &[])) / today).log10();
        // 3 dB either way covers a mono sum taken as a mean, a power sum
        // or a plain sum.
        assert!(ratio.abs() < 3.5, "{amount}: {ratio} dB");
    }
    // A setting that is ignored would pass the lines above.
    assert!(rig.words(&pong(0.), &[]) != rig.words(&pong(1.), &[]));
}

#[test]
fn e3_a_hit_on_one_side_keeps_its_level() {
    for (left, right) in [(0.9, 0.), (0., 0.9)] {
        let rig = Rig::new(&hit(left, right));
        let today = energy(&rig.print(&pong(0.), &[]));
        for amount in [0.25, 0.5, 0.75, 1.] {
            let ratio = 10. * (energy(&rig.print(&pong(amount), &[])) / today).log10();
            // The two sides meet at -3 dB, by way of a shallow dip.
            assert!((-5.0..0.5).contains(&ratio), "{amount}: {ratio} dB");
        }
    }
}

#[test]
fn e3_automation_to_and_from_zero() {
    let rig = Rig::new(&noise(0.8, N));
    let base = echoes(&[ms(10.), feedback(0.)]);
    let plain = rig.print(&base, &[]);
    let mut lanes = base.clone();
    lanes.push(lane("ping_pong", &[(0., 0.), (1., 1.), (2., 0.)]));
    let out = rig.print(&lanes, &[]);
    assert!(out[..BEAT] == plain[..BEAT]);
    assert!(distance(&out[BEAT + 1000..2 * BEAT], &plain[BEAT + 1000..2 * BEAT]) > 0.01);
    assert!(distance(&out[2 * BEAT + 2000..], &plain[2 * BEAT + 2000..]) <= 2. * LSB);
    // Every few milliseconds, with the longest tail.
    let points: Vec<(f64, f64)> = (0..300)
        .map(|i| (i as f64 * 0.0131, [0., 1., 0.5][i % 3]))
        .collect();
    let lanes = echoes(&[ms(20.), feedback(0.85), lane("ping_pong", &points)]);
    let out = rig.print(&lanes, &[]);
    assert!(peak(&out) < 0.8 + 2. * 0.34 * 0.8 / (1. - 0.85));
    assert!(rms(&channel(&out[..N], 1)) > 0.1);
}

// ---- The pass filters: low_pass_hz, high_pass_hz, pass_resonance ---------

const PASSES: [(&str, f64); 2] = [("high_pass_hz", 20.), ("low_pass_hz", 20000.)];

/// What is left of a sine, in dB, once the filter has settled.
fn response(lanes: &[Value], hz: f64) -> f64 {
    let rig = Rig::new(&sine(hz, 0.25, N));
    let middle = |s: &Signal| rms(&channel(&s[N / 4..3 * N / 4], 0));
    20. * (middle(&rig.print(lanes, &[])) / (0.25 / 2f64.sqrt())).log10()
}

#[test]
fn passes_open_change_no_sample() {
    let rig = Rig::new(&noise(0.9, N));
    let open = PASSES.map(|(param, open)| lane(param, &[(0., open)]));
    let peak = lane("pass_resonance", &[(0., 1.)]);
    assert_eq!(
        rig.words(&[open[0].clone(), open[1].clone(), peak.clone()], &[]),
        rig.words(&[], &[])
    );
    // Opened again after a sweep, they are out of the way once the 4 ms that
    // smooth every lane and a fade of 10 ms are over.
    let dry = rig.words(&[], &[]);
    for (param, open) in PASSES {
        let swept = rig.words(&[lane(param, &[(0., 900.), (2., open)]), peak.clone()], &[]);
        assert!(swept[..BEAT] != dry[..BEAT], "{param}");
        assert_eq!(swept[2 * BEAT + 700..], dry[2 * BEAT + 700..], "{param}");
    }
}

#[test]
fn passes_keep_one_side_and_fall_twelve_db_an_octave() {
    for (param, kept, one, two) in [
        ("low_pass_hz", 100., 4000., 8000.),
        ("high_pass_hz", 10000., 250., 125.),
    ] {
        let lanes = [lane(param, &[(0., 1000.)])];
        assert!(response(&lanes, kept).abs() < 0.1, "{param}");
        assert!((response(&lanes, 1000.) + 3.01).abs() < 0.05, "{param}");
        let (one, two) = (response(&lanes, one), response(&lanes, two));
        assert!((-25. ..-23.).contains(&one), "{param} {one}");
        assert!((-14. ..-11.8).contains(&(two - one)), "{param} {one} {two}");
    }
    // As steep next to the open end.
    let low = |hz| response(&[lane("high_pass_hz", &[(0., 30.)])], hz);
    assert!((low(30.) + 3.01).abs() < 0.1, "{}", low(30.));
    assert!((-13. ..-11.5).contains(&low(15.)), "{}", low(15.));
    let high = response(&[lane("low_pass_hz", &[(0., 18000.)])], 18000.);
    assert!((high + 3.01).abs() < 0.1, "{high}");
}

#[test]
fn pass_resonance_lifts_the_cutoff_only() {
    for (param, _) in PASSES {
        let lanes = |r: f64| {
            [
                lane(param, &[(0., 1000.)]),
                lane("pass_resonance", &[(0., r)]),
            ]
        };
        let at = |r, hz| response(&lanes(r), hz);
        assert!((at(1., 1000.) - 20. * 12f64.log10()).abs() < 0.3, "{param}");
        assert!(at(0.5, 1000.) > at(0., 1000.) + 9., "{param}");
        for far in [100., 10000.] {
            assert!((at(1., far) - at(0., far)).abs() < 0.3, "{param} {far}");
        }
    }
}

#[test]
fn passes_come_after_the_echo_and_before_the_eq() {
    let input = noise(0.2, N);
    let passes = [
        lane("low_pass_hz", &[(0., 700.)]),
        lane("high_pass_hz", &[(0., 200.)]),
        lane("pass_resonance", &[(0., 0.5)]),
    ];
    let echo = [
        lane("delay_send", &[(0., 0.5)]),
        lane("delay_ms", &[(0., 37.)]),
    ];
    composes(&input, &echo, &passes, &[]);
    let later = [
        lane("comp_mix", &[(0., 1.)]),
        lane("threshold_db", &[(0., -40.)]),
        lane("color", &[(0., 1.)]),
    ];
    composes(&input, &passes, &later, &[]);
}

#[test]
fn passes_sweep_without_a_click_and_survive_jumps() {
    // Zipper steps would show above a slow sine as broadband residue.
    let rig = Rig::new(&sine(60., 0.8, N));
    let ride = |param: &str, from: f64, to: f64| json!({"param":param,"points":[{"beat":0,"value":from},{"beat":4,"value":to}]});
    let still = step(&channel(&rig.print(&[], &[])[..N], 0));
    for lanes in [
        [ride("low_pass_hz", 200., 20000.)],
        [ride("high_pass_hz", 20., 2000.)],
    ] {
        let moving = rig.print(&lanes, &[]);
        assert!(step(&channel(&moving[..N], 0)) < 1.1 * still, "{lanes:?}");
    }
    // A jump out of, into or past the open end is no louder a step than one
    // between two cutoffs.
    let jump = |param: &str, from: f64, to: f64| {
        let points = json!([{"beat":0,"value":from,"curve":"hold"},{"beat":1,"value":to}]);
        let out = rig.print(&[json!({"param":param,"points":points})], &[]);
        step(&channel(&out[BEAT / 2..3 * BEAT / 2], 0))
    };
    for (param, open, one, two) in [
        ("high_pass_hz", 20., 41., 2000.),
        ("low_pass_hz", 20000., 15000., 300.),
    ] {
        for (a, b) in [(one, two), (two, one)] {
            let end = |x: f64| if x == one { open } else { x };
            let (plain, opened) = (jump(param, a, b), jump(param, end(a), end(b)));
            assert!(opened <= 1.2 * plain, "{param} {a} {b}: {opened} {plain}");
        }
    }
    let rig = Rig::new(&noise(0.999, N));
    let jumps = |param: &str, by: usize, values: [f64; 5]| {
        let points: Vec<(f64, f64)> = (0..200)
            .map(|i| (i as f64 * 0.02, values[(i * by) % 5]))
            .collect();
        lane(param, &points)
    };
    let out = rig.print(
        &[
            jumps("low_pass_hz", 1, [20., 20000., 440., 19999., 60.]),
            jumps("high_pass_hz", 2, [20000., 20., 440., 20.01, 9000.]),
            jumps("pass_resonance", 3, [1., 0., 0.5, 1., 1.]),
        ],
        &[],
    );
    assert!(peak(&out) < 16., "{}", peak(&out));
    assert!(out[N + RATE..].iter().flatten().all(|x| x.abs() < 1e-3));
}

#[test]
fn passes_work_on_every_voice() {
    let (dir, score) = band();
    let plain = render(dir.path(), &with_lanes(&score, &[]), &VOICES);
    let low = with_lanes(&score, &[lane("low_pass_hz", &[(0., 100.)])]);
    for ((voice, a), b) in VOICES
        .iter()
        .zip(&plain)
        .zip(render(dir.path(), &low, &VOICES))
    {
        assert!(*a != b, "{voice}");
    }
}
