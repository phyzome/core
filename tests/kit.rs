//! The drum kit's `resonator_key`, eight modes and pitch sweep, measured on the
//! PCM words of whole-layer renders.
use phyzome::audio;
use phyzome::control::{Curve, Lane, Param, Point};
use phyzome::model::{Drum, Layer, Note, Project, Resonator};
use std::f64::consts::{LN_10, TAU};

const KIT: [&str; 3] = ["thump", "rim", "tick"];
const RATE: f64 = 48_000.;
const BEAT: usize = 24_000;
/// One 24-bit word. Sums of separately rounded renders differ by a few.
const WORD: f64 = 1. / 8_388_608.;

fn note(beat: f64, len: f64, key: u8) -> Note {
    Note {
        beat,
        len,
        key,
        vel: 127,
    }
}

/// One dry drum, without noise, held for one beat (half a second) on `key`.
fn layer(voice: &str, key: u8) -> Layer {
    let mut drum = Drum::for_voice(voice).unwrap();
    drum.noise = 0.;
    Layer {
        clips: vec![],
        duck: None,
        voice_processing: None,
        resonators: None,
        resonator_key: None,
        continuous: None,
        group: None,
        off: vec![],
        id: "solo".into(),
        voice: voice.into(),
        gain: 0.1,
        pan: 0.,
        width: 1.,
        bass_mono_hz: 0.,
        tone: 0.4,
        space: 0.,
        mute: false,
        synth: None,
        drum: Some(drum),
        performance: None,
        lanes: vec![],
        gestures: vec![],
        notes: vec![note(0., 1., key)],
        automation: vec![],
    }
}

fn drum(layer: &mut Layer) -> &mut Drum {
    layer.drum.as_mut().unwrap()
}

/// `(frequency_hz, amplitude, decay_ms)` for each mode.
fn bank(voice: &str, key: u8, modes: &[(f64, f64, f64)]) -> Layer {
    let mut l = layer(voice, key);
    l.resonators = Some(
        modes
            .iter()
            .map(|&(frequency_hz, amplitude, decay_ms)| Resonator {
                frequency_hz,
                amplitude,
                decay_ms,
            })
            .collect(),
    );
    l
}

fn sweep(mut l: Layer, semitones: f64, ms: f64) -> Layer {
    let d = drum(&mut l);
    d.sweep_semitones = semitones;
    d.sweep_ms = ms;
    l
}

fn keyed(mut l: Layer, key: f64) -> Layer {
    l.resonator_key = Some(key);
    l
}

/// Each value holds until the next point.
fn lane(param: Param, points: &[(f64, f64)]) -> Lane {
    Lane {
        param,
        points: points
            .iter()
            .enumerate()
            .map(|(i, &(beat, value))| Point {
                beat,
                value,
                // The last point has nothing to hold until.
                curve: if i + 1 < points.len() {
                    Curve::Hold
                } else {
                    Curve::Linear
                },
                c1: None,
                c2: None,
            })
            .collect(),
    }
}

/// The three ways a drum reaches its renderer: no lanes; a lane of a drum
/// control (settings are read per strike); and lanes of something else only.
#[derive(Clone, Copy, Debug)]
enum Path {
    Plain,
    DrumLane,
    OtherLane,
}
const PATHS: [Path; 3] = [Path::Plain, Path::DrumLane, Path::OtherLane];

fn on(mut l: Layer, path: Path) -> Layer {
    match path {
        Path::Plain => {}
        Path::DrumLane => {
            let tune = drum(&mut l).tune_semitones;
            l.lanes.push(lane(Param::TuneSemitones, &[(0., tune)]));
        }
        // With nothing sent to the delay, its time changes no sound.
        Path::OtherLane => l.lanes.push(lane(Param::DelayMs, &[(0., 120.)])),
    }
    l
}

/// The left channel of the layer's stem, full scale 1.
fn render(l: &Layer) -> Vec<f64> {
    let project = Project {
        version: 1,
        saved_by: None,
        title: "Kit".into(),
        bpm: 120.,
        tempo_map: vec![],
        video: None,
        beats: 2.,
        seed: 7,
        memory: None,
        layers: vec![l.clone()],
    };
    let out = tempfile::tempdir().unwrap();
    audio::render(&project, out.path()).unwrap();
    let wav = std::fs::read(out.path().join("stems/solo.wav")).unwrap();
    wav[44..]
        .as_chunks::<6>()
        .0
        .iter()
        .map(|b| f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) * WORD)
        .collect()
}

fn peak(x: &[f64]) -> f64 {
    x.iter().fold(0., |m, v| m.max(v.abs()))
}

fn audible(l: &Layer) -> Vec<f64> {
    let x = render(l);
    assert!(peak(&x) > 0.005, "silent render: {}", peak(&x));
    x
}

/// The largest distance between `a` and the sum of `parts`, in words.
fn words_from(a: &[f64], parts: &[&[f64]]) -> f64 {
    (0..a.len())
        .map(|i| (a[i] - parts.iter().map(|p| p[i]).sum::<f64>()).abs())
        .fold(0., f64::max)
        / WORD
}

fn less(a: &[f64], b: &[f64]) -> Vec<f64> {
    a.iter().zip(b).map(|(a, b)| a - b).collect()
}

/// Upward zero crossings give one `(middle time, frequency)` per period.
fn periods(x: &[f64], from: f64, to: f64) -> Vec<(f64, f64)> {
    let crossings: Vec<f64> = ((from * RATE) as usize..(to * RATE) as usize)
        .filter(|&i| x[i] <= 0. && x[i + 1] > 0.)
        .map(|i| (i as f64 - x[i] / (x[i + 1] - x[i])) / RATE)
        .collect();
    assert!(crossings.len() > 3, "too few periods in {from}..{to}");
    crossings
        .windows(2)
        .map(|w| ((w[0] + w[1]) / 2., 1. / (w[1] - w[0])))
        .collect()
}

/// Every period from `from` to `to` follows `hz(t)`.
fn follows(x: &[f64], from: f64, to: f64, tolerance: f64, hz: impl Fn(f64) -> f64) {
    for (t, measured) in periods(x, from, to) {
        let expected = hz(t);
        assert!(
            (measured / expected - 1.).abs() < tolerance,
            "at {t:.4} s: {measured:.1} Hz, expected {expected:.1} Hz"
        );
    }
}

/// Hann-windowed magnitude at `hz`, for `len` seconds centred on `centre`.
fn magnitude(x: &[f64], centre: f64, len: f64, hz: f64) -> f64 {
    let n = (len * RATE) as usize;
    let start = (centre * RATE) as usize - n / 2;
    let (mut re, mut im) = (0., 0.);
    for i in 0..n {
        let w = 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos();
        let phase = TAU * hz * i as f64 / RATE;
        re += w * x[start + i] * phase.cos();
        im += w * x[start + i] * phase.sin();
    }
    2. * re.hypot(im) / (0.5 * n as f64)
}

/// The strongest frequency within `span` (a fraction) of `near`.
fn strongest(x: &[f64], centre: f64, len: f64, near: f64, span: f64) -> f64 {
    let steps = (near * span * 4.).ceil() as i32; // a quarter of a hertz
    (-steps..=steps)
        .map(|i| near + f64::from(i) * 0.25)
        .map(|hz| (magnitude(x, centre, len, hz), hz))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap()
        .1
}

fn ratio(semitones: f64) -> f64 {
    (semitones / 12.).exp2()
}

/// The specified sweep: the factor on every pitch, `t` seconds after a strike.
fn swept(t: f64, semitones: f64, ms: f64) -> f64 {
    ratio(semitones * (-t * 1000. / ms).exp())
}

// ---- K1: resonator_key ----------------------------------------------------

// Modes up to the highest a bank may hold: at its own key none may be faded.
const FULL: [(f64, f64, f64); 4] = [
    (110., 0.4, 900.),
    (731., 0.3, 400.),
    (15_500., 0.2, 300.),
    (18_000., 0.2, 300.),
];

#[test]
fn k1_at_its_key_a_bank_sounds_exactly_as_without_the_setting() {
    for voice in KIT {
        for key in [0, 48, 127] {
            for path in PATHS {
                let mut plain = bank(voice, key, &FULL);
                // The stock noise stays on: it must not move either.
                *drum(&mut plain) = Drum::for_voice(voice).unwrap();
                let plain = on(plain, path);
                let same = keyed(plain.clone(), f64::from(key));
                assert!(audible(&plain) == render(&same), "{voice} {key} {path:?}");
            }
        }
    }
}

#[test]
fn k1_without_the_setting_a_bank_ignores_key_and_tune() {
    for voice in KIT {
        for path in PATHS {
            let modes = [(440., 0.5, 500.)];
            let reference = audible(&on(bank(voice, 48, &modes), path));
            let mut other = bank(voice, 72, &modes);
            drum(&mut other).tune_semitones = 7.;
            assert!(reference == render(&on(other, path)), "{voice} {path:?}");
        }
    }
}

#[test]
fn k1_key_and_tune_move_every_mode_by_their_ratio() {
    // (note key, resonator_key, tune); 48.5 because the key need not be whole.
    let cases = [
        (60, 48., 0.),
        (36, 48., 0.),
        (48, 48., 7.),
        (48, 48., -12.),
        (55, 48.5, 3.),
        (0, 12., 0.),
    ];
    for voice in KIT {
        for (i, (key, root, tune)) in cases.into_iter().enumerate() {
            let path = PATHS[i % 3];
            let factor = ratio(f64::from(key) - root + tune);
            // A lone sine at a time, so zero crossings give its frequency.
            for hz in [400., 2000.] {
                let mut l = keyed(bank(voice, key, &[(hz, 0.8, 2000.)]), root);
                drum(&mut l).tune_semitones = tune;
                let x = audible(&on(l, path));
                // 0.1 % is under two cents; interpolation is far finer.
                follows(&x, 0.05, 0.4, 0.001, |_| hz * factor);
            }
        }
    }
}

#[test]
fn k1_an_octave_up_equals_the_bank_written_an_octave_up() {
    let low = [(220., 0.6, 300.), (515., 0.3, 700.), (1290., 0.2, 90.)];
    let high = low.map(|(hz, a, ms)| (hz * 2., a, ms));
    for voice in KIT {
        for path in PATHS {
            let shifted = audible(&on(keyed(bank(voice, 60, &low), 48.), path));
            let written = audible(&on(bank(voice, 60, &high), path));
            // The ratio is exactly 2; a few words allow another order of sums.
            let off = words_from(&shifted, &[&written]);
            assert!(off <= 4., "{voice} {path:?}: {off} words");
        }
    }
}

#[test]
fn k1_decay_times_do_not_scale() {
    for key in [36, 72] {
        let x = audible(&keyed(bank("thump", key, &[(1000., 0.8, 200.)]), 48.));
        // Level at 0.25 s against 0.15 s: one tenth of a second of a T60 of 0.2.
        let level = |from: usize| peak(&x[from..from + 2400]);
        let measured = level(12_000) / level(7200);
        let expected = 0.001_f64.powf(0.1 / 0.2);
        // Peaks of a 50 ms window, at least 6 periods of the lower pitch.
        assert!(
            (measured / expected - 1.).abs() < 0.05,
            "{key}: {measured} vs {expected}"
        );
    }
}

#[test]
fn k1_a_laned_tune_replaces_the_fixed_one() {
    let modes = [(500., 0.8, 2000.)];
    for voice in KIT {
        let mut laned = keyed(bank(voice, 48, &modes), 48.);
        drum(&mut laned).tune_semitones = -5.;
        laned.lanes.push(lane(Param::TuneSemitones, &[(0., 7.)]));
        follows(&audible(&laned), 0.05, 0.4, 0.001, |_| 500. * ratio(7.));
    }
}

#[test]
fn k1_a_laned_tune_is_latched_at_each_strike() {
    let modes = [(500., 0.5, 1500.)];
    let strike = |beat: f64, tune: f64| {
        let mut l = keyed(bank("rim", 48, &modes), 48.);
        l.notes = vec![note(beat, 0.5, 48)];
        drum(&mut l).tune_semitones = tune;
        audible(&l)
    };
    let mut both = keyed(bank("rim", 48, &modes), 48.);
    both.notes = vec![note(0., 0.5, 48), note(1., 0.5, 48)];
    // The lane moves while the first hit still rings, before the second.
    both.lanes.push(lane(
        Param::TuneSemitones,
        &[(0., 0.), (0.2, 12.), (1., 5.), (1.2, -9.)],
    ));
    assert!(strike(1., 5.) != strike(1., 0.), "tune is not heard");
    let off = words_from(&audible(&both), &[&strike(0., 0.), &strike(1., 5.)]);
    assert!(off <= 4., "{off} words");
}

/// What the mode at `hz` adds to a bank that also has a 100 Hz mode, and what
/// that low mode sounds like, `semitones` above the written pitch.
fn pushed(voice: &str, hz: f64, semitones: u8, path: Path) -> (Vec<f64>, Vec<f64>) {
    let low = (100., 0.4, 2000.);
    let with =
        |modes: &[(f64, f64, f64)]| audible(&on(keyed(bank(voice, semitones, modes), 0.), path));
    let alone = with(&[low]);
    (less(&with(&[low, (hz, 0.8, 2000.)]), &alone), alone)
}

#[test]
fn k1_a_mode_pushed_past_the_limit_is_gone_not_folded_or_held_at_a_ceiling() {
    // Targets: 19.5 kHz, 24 kHz (Nyquist), 36 kHz (folds to 12 kHz) and far
    // beyond. The 100 Hz mode beside each stays well inside the band.
    for voice in KIT {
        for (hz, semitones) in [(9750., 12), (12_000., 12), (18_000., 12), (12_000., 60)] {
            for path in PATHS {
                let (high, low) = pushed(voice, hz, semitones, path);
                let low_hz = 100. * ratio(f64::from(semitones));
                follows(&low, 0.05, 0.3, 0.001, |_| low_hz);
                // 0.8 sounds near 0.05 here; a few words is silence.
                assert!(
                    peak(&high) <= 4. * WORD,
                    "{voice} {hz} +{semitones} {path:?}: {}",
                    peak(&high)
                );
            }
        }
    }
}

#[test]
fn k1_the_alias_guard_counts_tune_as_well_as_key() {
    let modes = [(12_000., 0.8, 2000.)];
    let level = peak(&audible(&bank("thump", 48, &modes)));
    let mut tuned = keyed(bank("thump", 48, &modes), 48.);
    drum(&mut tuned).tune_semitones = 12.;
    assert!(peak(&render(&tuned)) <= 0.001 * level);
    let mut down = keyed(bank("thump", 60, &modes), 48.);
    drum(&mut down).tune_semitones = -12.;
    assert!(peak(&audible(&down)) >= 0.95 * level);
}

#[test]
fn k1_a_shifted_mode_well_below_the_limit_keeps_its_level() {
    // 7.5 kHz an octave up is 15 kHz: not yet "approaching 18-19 kHz".
    let shifted = audible(&keyed(bank("thump", 60, &[(7500., 0.8, 2000.)]), 48.));
    let written = audible(&bank("thump", 60, &[(7500., 0.8, 2000.)]));
    let level = |x: &[f64], hz| magnitude(x, 0.2, 0.1, hz);
    let kept = level(&shifted, 15_000.) / level(&written, 7500.);
    // 1 dB, with no room for a fade that starts far below the limit.
    assert!((0.89..1.12).contains(&kept), "{kept}");
}

#[test]
fn k1_a_shifted_mode_is_full_at_18_khz_and_fading_above_it() {
    let written = peak(&audible(&bank("thump", 60, &[(6000., 0.8, 2000.)])));
    let shifted = |hz: f64| {
        peak(&render(&keyed(
            bank("thump", 60, &[(hz / 2., 0.8, 2000.)]),
            48.,
        ))) / written
    };
    let kept = shifted(17_990.);
    assert!((0.97..1.03).contains(&kept), "{kept}");
    let fading = shifted(18_750.);
    assert!((0.05..0.95).contains(&fading), "{fading}");
}

// ---- K2: up to eight modes ------------------------------------------------

#[test]
fn k2_six_seven_and_eight_modes_each_sound_at_their_own_frequency() {
    let modes: [(f64, f64, f64); 8] =
        [200., 370., 610., 950., 1400., 2300., 3700., 6100.].map(|hz| (hz, 0.2, 2000.));
    for voice in KIT {
        for path in PATHS {
            let solo = modes.map(|m| audible(&on(bank(voice, 48, &[m]), path)));
            for (i, x) in solo.iter().enumerate() {
                let found = strongest(x, 0.2, 0.2, modes[i].0, 0.05);
                assert!((found - modes[i].0).abs() <= 1., "{found}");
            }
            for n in 6..=8 {
                let x = audible(&on(bank(voice, 48, &modes[..n]), path));
                // Modes add, so the bank is the sum of each mode by itself
                // (half a word of rounding per render).
                let parts: Vec<_> = solo[..n].iter().map(Vec::as_slice).collect();
                let off = words_from(&x, &parts);
                assert!(off <= n as f64 + 2., "{voice} {n} {path:?}: {off}");
            }
        }
    }
}

// ---- K3: sweep ------------------------------------------------------------

#[test]
fn k3_no_sweep_changes_no_sample_whatever_its_length() {
    for voice in KIT {
        for path in PATHS {
            let mut stock = layer(voice, 48);
            *drum(&mut stock) = Drum::for_voice(voice).unwrap();
            let custom = keyed(bank(voice, 60, &FULL), 48.);
            for l in [stock, custom] {
                let reference = audible(&on(l.clone(), path));
                for ms in [1., 500.] {
                    assert!(reference == render(&on(sweep(l.clone(), 0., ms), path)));
                }
            }
        }
    }
}

#[test]
fn k3_a_bank_follows_the_sweep_with_accumulated_phase() {
    for voice in KIT {
        for (i, (semitones, ms)) in [(12., 60.), (-12., 200.), (24., 500.), (-24., 60.), (7., 1.)]
            .into_iter()
            .enumerate()
        {
            let l = sweep(bank(voice, 48, &[(1000., 0.8, 2000.)]), semitones, ms);
            let x = audible(&on(l, PATHS[i % 3]));
            // From 8 ms, past the attack. 1 %: the pitch moves inside one
            // period, most at -24 (250 Hz, 60 ms). Phase taken as f(t) × t is
            // wrong by tens of percent.
            follows(&x, 0.008, 0.45, 0.01, |t| 1000. * swept(t, semitones, ms));
        }
    }
}

#[test]
fn k3_sweep_applies_on_top_of_key_and_laned_tune() {
    let mut l = sweep(
        keyed(bank("tick", 55, &[(600., 0.8, 2000.)]), 48.),
        9.,
        150.,
    );
    l.lanes.push(lane(Param::TuneSemitones, &[(0., -3.)]));
    follows(&audible(&l), 0.008, 0.45, 0.01, |t| {
        600. * ratio(7. - 3.) * swept(t, 9., 150.)
    });
}

#[test]
fn k3_each_strike_sweeps_from_its_own_start() {
    for voice in KIT {
        for path in PATHS {
            let at = |beat: f64| {
                let mut l = sweep(layer(voice, 57), -10., 80.);
                l.notes = vec![note(beat, 0.5, 57)];
                audible(&on(l, path))
            };
            let (first, later) = (at(0.), at(1.));
            assert!(later[..BEAT].iter().all(|&v| v == 0.));
            let n = later.len() - BEAT;
            assert!(later[BEAT..] == first[..n], "{voice} {path:?}");
            // And the sweep did something.
            let mut unswept = layer(voice, 57);
            unswept.notes = vec![note(0., 0.5, 57)];
            assert!(first != render(&on(unswept, path)), "{voice} {path:?}");
        }
    }
}

/// Compare the strongest frequency near `hz` of the swept and written drum.
fn moves(l: Layer, path: Path, hz: f64, times: [f64; 3], semitones: f64, ms: f64) {
    let written = audible(&on(l.clone(), path));
    let moved = audible(&on(sweep(l.clone(), semitones, ms), path));
    for t in times {
        let before = strongest(&written, t, 0.03, hz, 0.06);
        let after = strongest(&moved, t, 0.03, before * swept(t, semitones, ms), 0.08);
        let measured = after / before;
        let expected = swept(t, semitones, ms);
        // Decay does not depend on pitch, so the partial arrives at about its
        // level; a side lobe of something else is 20 dB and more below.
        let level = magnitude(&moved, t, 0.03, after) / magnitude(&written, t, 0.03, before);
        // 2.5 %: a 30 ms window of a gliding, decaying partial. A sweep that
        // is missing, or replaces the drum's own bend, is off by 18 % or more.
        assert!(
            (measured / expected - 1.).abs() < 0.025 && (0.5..2.).contains(&level),
            "{} {path:?} {hz} Hz at {t}: ×{measured:.3}, expected ×{expected:.3}, level ×{level:.2}",
            l.voice
        );
    }
}

/// A stock drum with a long, undamped ring and only its lower (`body`) or
/// upper (`strike`) partials.
fn stock(voice: &str, key: u8, body: f64, strike: f64) -> Layer {
    let mut l = layer(voice, key);
    let d = drum(&mut l);
    (d.body, d.strike, d.damping, d.decay_ms) = (body, strike, 0., 600.);
    l
}

#[test]
fn k3_stock_tones_sweep_and_keep_their_own_bend() {
    for path in PATHS {
        // Key 69 is 440 Hz. Thump's own bend falls as 1 + 1.45 e^-52t and is
        // still 1.18 at 40 ms, so the sweep must multiply it.
        for semitones in [12., -12.] {
            let l = stock("thump", 69, 1., 0.);
            for at in [0.04_f64, 0.05, 0.06] {
                let bend = 440. * (1. + 1.45 * (-52. * at).exp());
                moves(l.clone(), path, bend, [at; 3], semitones, 500.);
            }
            moves(l, path, 440., [0.12, 0.2, 0.3], semitones, 300.);
        }
        for (voice, partial) in [("rim", 1.), ("tick", 1.92)] {
            let l = stock(voice, 69, 1., 0.);
            moves(l, path, 440. * partial, [0.05, 0.15, 0.3], -12., 300.);
        }
    }
}

#[test]
fn k3_stock_upper_partials_sweep_too() {
    // body 0 leaves only the two upper partials, which have no bend.
    for path in PATHS {
        for (voice, partial) in [("thump", 5.2), ("rim", 7.27), ("tick", 5.83)] {
            let l = stock(voice, 57, 0., 1.);
            moves(l, path, 220. * partial, [0.03, 0.05, 0.07], -12., 500.);
        }
    }
}

#[test]
fn k3_the_noise_does_not_move() {
    for voice in KIT {
        for path in PATHS {
            let with = |noise: f64, body: f64, semitones: f64| {
                let mut l = sweep(layer(voice, 57), semitones, 100.);
                let d = drum(&mut l);
                (d.noise, d.body, d.strike) = (noise, body, body);
                render(&on(l, path))
            };
            // Noise alone: not one sample changes.
            let noise = with(1., 0., 0.);
            assert!(peak(&noise) > 0.001, "{voice}: no noise");
            assert!(noise == with(1., 0., 17.), "{voice} {path:?}");
            // Under swept tones it is still the same noise.
            let added = less(&with(1., 0.8, 17.), &with(0., 0.8, 17.));
            let off = words_from(&added, &[&noise]);
            assert!(off <= 4., "{voice} {path:?}: {off} words");
            assert!(with(0., 0.8, 17.) != with(0., 0.8, 0.), "{voice}: no sweep");

            // The same beside a custom bank.
            let custom = |amplitude: f64, semitones: f64| {
                let mut l = bank(voice, 57, &[(500., amplitude, 500.)]);
                drum(&mut l).noise = 1.;
                render(&on(sweep(l, semitones, 100.), path))
            };
            assert!(custom(0., 0.) == custom(0., -17.), "{voice} {path:?}");
            assert!(custom(0.8, 0.) != custom(0.8, -17.), "{voice}: no sweep");
        }
    }
}

#[test]
fn k3_the_pitch_never_clicks_and_decay_does_not_scale() {
    for (semitones, ms) in [(24., 1.), (24., 30.), (-24., 1.), (-24., 500.)] {
        let plain = bank("thump", 48, &[(1000., 0.8, 300.)]);
        let written = audible(&plain);
        let x = audible(&sweep(plain, semitones, ms));
        assert!(x != written);
        // A sine moves at most 2π f/RATE of its peak per sample; the attack
        // and release add under 2 % of the peak.
        let top = peak(&written);
        for (i, w) in x.windows(2).enumerate() {
            let hz = 1000. * swept(i as f64 / RATE, semitones, ms);
            let limit = top * (1.05 * TAU * hz.min(19_000.) / RATE + 0.03);
            assert!(
                (w[1] - w[0]).abs() <= limit,
                "{semitones} {ms}: a step of {} at {i}",
                w[1] - w[0]
            );
        }
        // Peaks around 0.2 s, where the fastest sweeps have settled and the
        // slowest is at 250 Hz, still 5 periods in the window.
        let level = |x: &[f64]| peak(&x[9120..10_080]);
        let kept = level(&x) / level(&written);
        let decayed = (-3. * LN_10 * 0.01 / 0.3).exp();
        assert!(kept > decayed && kept < 1. / decayed, "{semitones}: {kept}");
    }
}

#[test]
fn k3_a_bank_swept_past_the_limit_is_silent_there_and_returns_without_folding() {
    // 12 kHz swept two octaves up: above 19.5 kHz for the first 105 ms of a
    // 100 ms sweep. Folding or a ceiling would be heard in those.
    for voice in KIT {
        for path in PATHS {
            let plain = bank(voice, 48, &[(12_000., 0.8, 2000.)]);
            let written = audible(&on(plain.clone(), path));
            let x = audible(&on(sweep(plain, 24., 100.), path));
            let top = peak(&written);
            let early = peak(&x[..4800]);
            assert!(early <= 0.01 * top, "{voice} {path:?}: {}", early / top);
            // Settled by 0.45 s (under 1 % above), it sounds in full again.
            let back = magnitude(&x, 0.45, 0.02, 12_000. * swept(0.45, 24., 100.))
                / magnitude(&written, 0.45, 0.02, 12_000.);
            assert!((0.85..1.15).contains(&back), "{voice} {path:?}: {back}");
        }
    }
}

#[test]
fn k3_the_limit_follows_the_swept_pitch_not_the_settled_one() {
    // 12 kHz an octave up settles at 24 kHz, but two octaves of sweep start it
    // at 6 kHz: heard in full to 18 kHz (157 ms), gone from 19.5 kHz (190 ms).
    for voice in KIT {
        for path in PATHS {
            let written = audible(&on(bank(voice, 60, &[(6000., 0.8, 2000.)]), path));
            let l = keyed(bank(voice, 60, &[(12_000., 0.8, 2000.)]), 48.);
            let x = audible(&on(sweep(l, -24., 100.), path));
            // Peaks of one millisecond, against a mode that is never faded.
            let level = |t: f64| {
                let near = |x: &[f64]| peak(&x[(t * RATE) as usize - 24..][..48]);
                near(&x) / near(&written)
            };
            for t in [0.02, 0.05, 0.1, 0.15, 0.155] {
                let kept = level(t);
                assert!((0.95..1.05).contains(&kept), "{voice} {path:?} {t}: {kept}");
            }
            let fade = [0.155, 0.165, 0.173, 0.181, 0.191].map(level);
            assert!(
                fade.windows(2).all(|w| w[1] < w[0] - 0.05),
                "{voice} {path:?}: {fade:?}"
            );
            assert!(peak(&x[9170..]) <= 4. * WORD, "{voice} {path:?}");
        }
    }
}

#[test]
fn k3_stock_tones_swept_past_the_limit_are_silent_there() {
    // Tick on key 105 is 3520 Hz; its lowest partial is 6.76 kHz, which two
    // octaves of sweep hold above 19.5 kHz for the first 130 ms of 500.
    for path in PATHS {
        let mut l = stock("tick", 105, 1., 1.);
        l.gain = 0.5; // so few partials are in the band that 0.1 is faint
        let written = audible(&on(l.clone(), path));
        let x = audible(&on(sweep(l, 24., 500.), path));
        let early = peak(&x[..6000]) / peak(&written);
        assert!(early <= 0.005, "{path:?}: {early}");
    }
}

// ---- all together ---------------------------------------------------------

#[test]
fn kit_every_extreme_together_stays_finite_and_bounded() {
    let modes: [(f64, f64, f64); 8] = [
        (20., 1., 4000.),
        (18_000., 1., 5.),
        (20., 1., 5.),
        (18_000., 1., 4000.),
        (997., 1., 4000.),
        (4001., 1., 4000.),
        (9001., 1., 4000.),
        (15_000., 1., 4000.),
    ];
    for voice in KIT {
        for (semitones, ms) in [(24., 1.), (24., 500.), (-24., 1.), (-24., 500.)] {
            for (tune, key, root) in [
                (12., 127, 0.),
                (-12., 0, 127.),
                (12., 0, 0.),
                (-12., 127, 127.),
            ] {
                for custom in [true, false] {
                    let mut l = if custom {
                        keyed(bank(voice, key, &modes), root)
                    } else {
                        layer(voice, key)
                    };
                    let d = drum(&mut l);
                    (d.noise, d.body, d.strike, d.damping) = (1., 1., 1., 0.);
                    (d.decay_ms, d.tune_semitones) = (600., tune);
                    // `render` itself fails on a sample that is not finite.
                    let x = render(&sweep(l, semitones, ms));
                    // Eight full modes at gain 0.1 are 0.54; a trim or a
                    // runaway would pass 0.75.
                    let top = peak(&x);
                    assert!(
                        top > 0.0005 && top < 0.75,
                        "{voice} {semitones} {ms} {tune} {key} {root} {custom}: {top}"
                    );
                }
            }
        }
    }
}
