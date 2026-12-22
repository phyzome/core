//! `noise_resonance` on the continuous bed, measured on rendered stems.
mod common;

use serde_json::{Value, json};
use std::{f64::consts::TAU, fs, path::Path};

const RATE: usize = 48_000;
const BEAT: usize = 24_000;
/// Eight seconds of bed at 120 BPM.
const BEATS: usize = 16;
const GAIN: f64 = 0.5;
const COLORS: [&str; 3] = ["white", "pink", "brown"];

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

fn lowpass(hz: f64) -> Value {
    lane("noise_lowpass_hz", &[(0., hz)])
}

fn highpass(hz: f64) -> Value {
    lane("noise_highpass_hz", &[(0., hz)])
}

fn resonance(x: f64) -> Value {
    lane("noise_resonance", &[(0., x)])
}

fn score(color: &str, lanes: &[Value]) -> Value {
    json!({"version":1,"title":"Bed","bpm":120,"beats":BEATS,"seed":1,"layers":[
        {"id":"air","voice":"round","gain":GAIN,"pan":0,"tone":0.5,"space":0,"mute":false,
         "continuous":{"color":color,"seed":42},"lanes":lanes,"notes":[],"automation":[]}]})
}

/// The stem's left channel as 24-bit words. The bed is mono and centred.
fn words(color: &str, lanes: &[Value]) -> Vec<i32> {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("p"), score(color, lanes).to_string()).unwrap();
    cli(tmp.path(), &["render", "p", "out"]);
    let wav = fs::read(tmp.path().join("out/stems/air.wav")).unwrap();
    wav[44..]
        .as_chunks::<6>()
        .0
        .iter()
        .map(|f| {
            assert_eq!(f[..3], f[3..]);
            i32::from_le_bytes([0, f[0], f[1], f[2]]) >> 8
        })
        .collect()
}

fn full_scale(words: &[i32]) -> Vec<f64> {
    words.iter().map(|&w| f64::from(w) / 8_388_608.).collect()
}

fn print(color: &str, lanes: &[Value]) -> Vec<f64> {
    full_scale(&words(color, lanes))
}

const FFT: usize = 8192;

/// Hann-windowed average power spectrum.
fn spectrum(x: &[f64]) -> Vec<f64> {
    let mut power = vec![0.; FFT / 2];
    for block in x.windows(FFT).step_by(FFT / 2) {
        let mut a: Vec<(f64, f64)> = block
            .iter()
            .enumerate()
            .map(|(i, x)| (x * (0.5 - 0.5 * (TAU * i as f64 / FFT as f64).cos()), 0.))
            .collect();
        let mut j = 0;
        for i in 1..FFT {
            let mut bit = FFT >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                a.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= FFT {
            let (s, c) = (-TAU / len as f64).sin_cos();
            for start in (0..FFT).step_by(len) {
                let (mut wr, mut wi) = (1., 0.);
                for k in start..start + len / 2 {
                    let u = a[k];
                    let v = a[k + len / 2];
                    let t = (v.0 * wr - v.1 * wi, v.0 * wi + v.1 * wr);
                    a[k] = (u.0 + t.0, u.1 + t.1);
                    a[k + len / 2] = (u.0 - t.0, u.1 - t.1);
                    (wr, wi) = (wr * c - wi * s, wr * s + wi * c);
                }
            }
            len <<= 1;
        }
        for (p, v) in power.iter_mut().zip(&a) {
            *p += v.0 * v.0 + v.1 * v.1;
        }
    }
    power
}

/// The filters' response in dB: the same noise, filtered over unfiltered,
/// in a sixth of an octave around `hz`.
struct Response(Vec<f64>, Vec<f64>);

impl Response {
    fn new(filtered: &[f64], open: &[f64]) -> Self {
        Self(spectrum(filtered), spectrum(open))
    }

    fn at(&self, hz: f64) -> f64 {
        let bin = |f: f64| (f * FFT as f64 / RATE as f64).round() as usize;
        let range = bin(hz / 2f64.powf(1. / 12.))..=bin(hz * 2f64.powf(1. / 12.));
        let sum = |p: &[f64]| p[range.clone()].iter().sum::<f64>();
        10. * (sum(&self.0) / sum(&self.1)).log10()
    }

    /// Frequency and height of the highest point, in 24ths of an octave.
    fn top(&self, around: f64) -> (f64, f64) {
        (-72..=72)
            .map(|i| around * 2f64.powf(f64::from(i) / 24.))
            .map(|hz| (hz, self.at(hz)))
            .fold((0., f64::MIN), |a, b| if b.1 > a.1 { b } else { a })
    }

    /// Octaves from 3 dB below the top to the same on the other side.
    fn width(&self, around: f64) -> f64 {
        let (top, height) = self.top(around);
        let side = |dir: f64| {
            (1..96)
                .map(|i| f64::from(i) / 48.)
                .find(|o| self.at(top * 2f64.powf(dir * o)) < height - 3.)
                .unwrap_or(2.)
        };
        side(-1.) + side(1.)
    }
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

fn step(x: &[f64]) -> f64 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f64::max)
}

fn peak(x: &[f64]) -> f64 {
    x.iter().fold(0., |p, v| p.max(v.abs()))
}

/// The bed is held to -1..1; the layer's DC blocker can at most double that.
const BOUND: f64 = 2. * GAIN * std::f64::consts::FRAC_1_SQRT_2;

const FC: f64 = 500.;

#[test]
fn n1_zero_is_todays_bed() {
    for color in COLORS {
        for base in [
            vec![],
            vec![lowpass(FC)],
            vec![highpass(200.)],
            vec![lowpass(3000.), highpass(200.)],
            vec![lane("noise_lowpass_hz", &[(0., 0.), (4., 800.), (8., 0.)])],
        ] {
            let mut zero = base.clone();
            zero.push(resonance(0.));
            assert!(
                words(color, &base) == words(color, &zero),
                "{color} {base:?}"
            );
        }
    }
}

#[test]
fn n1_without_a_lowpass_there_is_nothing_to_resonate() {
    for color in COLORS {
        for base in [vec![], vec![lowpass(0.)], vec![highpass(1500.)]] {
            let today = words(color, &base);
            assert!(today.iter().any(|&w| w != 0));
            for amount in [0.001, 0.5, 1.] {
                let mut more = base.clone();
                more.push(resonance(amount));
                assert!(today == words(color, &more), "{color} {amount} {base:?}");
            }
        }
        // A lowpass that comes and goes: silent control in the gap.
        let gate = lane("noise_lowpass_hz", &[(0., FC), (4., 0.), (10., FC)]);
        let plain = words(color, std::slice::from_ref(&gate));
        let sharp = words(color, &[gate, resonance(1.)]);
        // A second for the layer's DC blocker to forget the peak.
        assert!(
            plain[6 * BEAT..10 * BEAT] == sharp[6 * BEAT..10 * BEAT],
            "{color}"
        );
        assert!(plain[..4 * BEAT] != sharp[..4 * BEAT], "{color}");
    }
}

#[test]
fn n1_a_peak_stands_at_the_cutoff_and_the_top_falls_faster() {
    for color in COLORS {
        let open = print(color, &[]);
        let today = Response::new(&print(color, &[lowpass(FC)]), &open);
        for amount in [0.5, 1.] {
            let r = Response::new(&print(color, &[lowpass(FC), resonance(amount)]), &open);
            let (hz, height) = r.top(FC);
            assert!(
                (hz / FC).log2().abs() < 0.34,
                "{color} {amount}: peak at {hz}"
            );
            assert!(
                height > r.at(FC / 4.) + 2. && height > r.at(FC * 4.) + 12.,
                "{color} {amount}: no peak"
            );
        }
        // One pole falls 6 dB an octave; clearly steeper is at least 9.
        let fall = |r: &Response| r.at(4. * FC) - r.at(8. * FC);
        assert!((fall(&today) - 6.).abs() < 1.5, "{color}: {}", fall(&today));
        for amount in [0.25, 0.5, 1.] {
            let r = Response::new(&print(color, &[lowpass(FC), resonance(amount)]), &open);
            assert!(fall(&r) > 9., "{color} {amount}: {}", fall(&r));
        }
    }
}

#[test]
fn n1_more_resonance_is_taller_and_narrower() {
    for color in COLORS {
        let open = print(color, &[]);
        let responses: Vec<Response> = [0.5, 0.75, 1.]
            .iter()
            .map(|&a| Response::new(&print(color, &[lowpass(FC), resonance(a)]), &open))
            .collect();
        // Height over the floor two octaves down, so level changes do not count.
        let tall: Vec<f64> = responses
            .iter()
            .map(|r| r.top(FC).1 - r.at(FC / 4.))
            .collect();
        let wide: Vec<f64> = responses.iter().map(|r| r.width(FC)).collect();
        assert!(
            tall.windows(2).all(|w| w[1] > w[0] + 1.),
            "{color}: {tall:?}"
        );
        assert!(wide.windows(2).all(|w| w[1] < w[0]), "{color}: {wide:?}");
    }
}

#[test]
fn n1_the_highpass_still_works_after_it() {
    let open = print("white", &[]);
    let response = |lanes: &[Value]| Response::new(&print("white", lanes), &open);
    let sharp = response(&[lowpass(FC), resonance(0.8)]);
    let both = response(&[lowpass(FC), resonance(0.8), highpass(2000.)]);
    let hp = response(&[highpass(2000.)]);
    assert!(hp.at(125.) < -18.);
    // The resonance is really there to be filtered.
    assert!(sharp.at(FC) > response(&[lowpass(FC)]).at(FC) + 3.);
    for hz in [125., 250., FC, 1000., 4000.] {
        let cut = both.at(hz) - sharp.at(hz);
        assert!(
            (cut - hp.at(hz)).abs() < 1.5,
            "{hz}: {cut} against {}",
            hp.at(hz)
        );
    }
}

#[test]
fn n1_the_peak_follows_a_moving_cutoff() {
    let open = print("white", &[]);
    let moving = lane("noise_lowpass_hz", &[(0., 300.), (8., 3000.)]);
    let out = print("white", &[moving, resonance(0.9)]);
    for (range, hz) in [(BEAT..8 * BEAT, 300.), (9 * BEAT..16 * BEAT, 3000.)] {
        let r = Response::new(&out[range.clone()], &open[range]);
        let (at, height) = r.top(1000.);
        assert!((at / hz).log2().abs() < 0.34, "peak at {at}, cutoff {hz}");
        assert!(height > r.at(hz / 4.) + 6.);
    }
}

#[test]
fn n1_sweeps_and_jumps_do_not_click() {
    for color in COLORS {
        let q = resonance(1.);
        // The roughest the bed is while it stays at the top cutoff.
        let still = step(&print(color, &[lowpass(4000.), q.clone()]));
        let glide = json!({"param":"noise_lowpass_hz",
            "points":[{"beat":0,"value":200},{"beat":2,"value":4000},
                      {"beat":4,"value":200},{"beat":16,"value":4000}]});
        let points: Vec<(f64, f64)> = (0..300)
            .map(|i| (i as f64 * 0.053, if i % 2 == 0 { 200. } else { 4000. }))
            .collect();
        let jumps = lane("noise_lowpass_hz", &points);
        let gate = lane(
            "noise_lowpass_hz",
            &[(0., 500.), (3., 0.), (5., 500.), (9., 0.)],
        );
        let ride = json!({"param":"noise_resonance",
            "points":[{"beat":0,"value":0},{"beat":1,"value":1},{"beat":2,"value":0},
                      {"beat":2.1,"value":1,"curve":"hold"},{"beat":4,"value":0}]});
        let dry = step(&print(color, &[]));
        for lanes in [
            vec![glide, q.clone()],
            vec![jumps, q.clone()],
            vec![gate, q.clone()],
            vec![lowpass(4000.), ride],
        ] {
            let out = print(color, &lanes);
            assert!(rms(&out[..16 * BEAT]) > 0.001);
            let jump = step(&out);
            assert!(
                jump < 1.6 * still.max(dry),
                "{color}: {jump}, still {still}"
            );
        }
    }
}

#[test]
fn n1_resonance_can_be_ridden_from_and_to_zero() {
    let base = [lowpass(FC)];
    let plain = words("pink", &base);
    let ride = lane("noise_resonance", &[(0., 0.), (4., 1.), (8., 0.)]);
    let out = words("pink", &[lowpass(FC), ride]);
    assert!(plain[..4 * BEAT] == out[..4 * BEAT]);
    assert!(plain[5 * BEAT..8 * BEAT] != out[5 * BEAT..8 * BEAT]);
    assert!(
        plain[10 * BEAT..]
            .iter()
            .zip(&out[10 * BEAT..])
            .all(|(a, b)| (a - b).abs() <= 1)
    );
}

#[test]
fn n1_every_extreme_stays_bounded() {
    let jumps = |param: &str, values: &[f64], every: f64| {
        let points: Vec<(f64, f64)> = (0..1000)
            .map(|i| (i as f64 * every, values[i % values.len()]))
            .take_while(|p| p.0 <= BEATS as f64)
            .collect();
        lane(param, &points)
    };
    for color in COLORS {
        let mut sets = vec![vec![
            jumps("noise_lowpass_hz", &[20000., 1., 0., 19999., 35.], 0.019),
            jumps("noise_resonance", &[1., 0., 1., 0.001], 0.023),
            jumps("noise_highpass_hz", &[0., 20000., 1.], 0.031),
        ]];
        for low in [0.001, 1., 35., 1000., 12000., 19999., 20000.] {
            sets.push(vec![lowpass(low), resonance(1.)]);
            sets.push(vec![lowpass(low), resonance(1.), highpass(20000.)]);
        }
        for lanes in sets {
            // Printing fails on anything that is not a number.
            let out = print(color, &lanes);
            assert!(peak(&out) <= BOUND, "{color} {lanes:?}: {}", peak(&out));
        }
        let loud = print(color, &[lowpass(1000.), resonance(1.)]);
        assert!(rms(&loud[..16 * BEAT]) > 0.01, "{color}");
        assert!(loud != print(color, &[lowpass(1000.)]), "{color}");
    }
}

#[test]
fn n1_the_bed_keeps_its_level_and_stays_off_the_limit() {
    let limit = GAIN * std::f64::consts::FRAC_1_SQRT_2;
    for color in COLORS {
        for hz in [50., 500., 3000., 12000.] {
            let level = |x: &[f64]| 20. * rms(&x[2 * BEAT..15 * BEAT]).log10();
            let plain = level(&print(color, &[lowpass(hz)]));
            for amount in [0.1, 0.5, 1.] {
                let out = print(color, &[lowpass(hz), resonance(amount)]);
                let change = level(&out) - plain;
                assert!(
                    change.abs() < 5.5 && peak(&out) < 0.9 * limit,
                    "{color} {hz} {amount}: {change} dB, peak {}",
                    peak(&out) / limit
                );
            }
        }
    }
}

#[test]
fn n1_preview_loops_carry_the_filter_state() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let lanes = [lowpass(300.), resonance(1.), highpass(40.)];
    fs::write(d.join("p"), score("pink", &lanes).to_string()).unwrap();
    cli(d, &["render", "p", "out"]);
    let request = json!({"layer":"air","start":1,"end":2,"loops":2,"join_ms":0});
    cli(d, &["preview", "p", "loop.wav", &request.to_string()]);
    let stem = fs::read(d.join("out/stems/air.wav")).unwrap();
    let capture = fs::read(d.join("loop.wav")).unwrap();
    assert!(capture[44..] == stem[44 + BEAT * 6..44 + 2 * BEAT * 6].repeat(2));
    // And what it carries is the resonant bed, not today's.
    let today = words("pink", &[lowpass(300.), highpass(40.)]);
    assert!(words("pink", &lanes) != today);
}

#[test]
fn n1_an_edit_with_no_lowpass_to_resonate_warns() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let original = score("white", &[]).to_string();
    let warnings = |ops: Value| -> Vec<String> {
        fs::write(d.join("p"), &original).unwrap();
        let reply = cli(d, &["edit", "p", &ops.to_string()]);
        reply["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| w.as_str().unwrap().to_string())
            .collect()
    };
    let op = |lane: Value| json!({"op":"lane","layer":"air","lane":lane});
    let idle = [
        json!([op(resonance(0.5))]),
        json!([op(lowpass(0.)), op(resonance(0.5))]),
        json!([op(resonance(0.5)), op(lowpass(0.))]),
        json!([op(highpass(300.)), op(resonance(1.))]),
    ];
    for ops in idle {
        let w = warnings(ops.clone());
        assert!(
            w.len() == 1 && w[0].contains("noise_resonance") && w[0].contains("noise_lowpass_hz"),
            "{ops}: {w:?}"
        );
    }
    let fine = [
        json!([op(resonance(0.))]),
        json!([op(lowpass(FC)), op(resonance(0.5))]),
        json!([op(resonance(0.5)), op(lowpass(FC))]),
        json!([
            op(lane("noise_lowpass_hz", &[(0., 0.), (4., FC)])),
            op(resonance(0.5))
        ]),
    ];
    for ops in fine {
        let w = warnings(ops.clone());
        assert!(w.is_empty(), "{ops}: {w:?}");
    }
}

#[test]
fn n1_taking_the_lowpass_away_warns() {
    let warnings = |lanes: &[Value], gestures: Value, op: Value| -> Vec<Value> {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let mut score = score("white", lanes);
        score["layers"][0]["gestures"] = gestures;
        fs::write(d.join("p"), score.to_string()).unwrap();
        let reply = cli(d, &["edit", "p", &json!([op]).to_string()]);
        reply["warnings"].as_array().cloned().unwrap_or_default()
    };
    let remove = |param: &str| json!({"op":"remove_lane","layer":"air","param":param});
    let gesture = json!([{"id":"open","points":[{"beat":0,"value":0},{"beat":4,"value":1}],
        "links":[{"param":"noise_lowpass_hz","from":100,"to":900}]}]);
    let both = [lowpass(FC), resonance(0.5)];
    for w in [
        warnings(&both, json!([]), remove("noise_lowpass_hz")),
        warnings(
            &[resonance(0.5)],
            gesture,
            json!({"op":"remove_gesture","layer":"air","id":"open"}),
        ),
    ] {
        assert!(
            w.len() == 1 && w[0].as_str().unwrap().contains("noise_resonance"),
            "{w:?}"
        );
    }
    assert!(warnings(&both, json!([]), remove("noise_resonance")).is_empty());
    // Already idle, and this edit is about something else.
    let other = json!({"op":"lane","layer":"air","lane":highpass(90.)});
    assert!(warnings(&[resonance(0.5)], json!([]), other).is_empty());
}
