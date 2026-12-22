//! An LFO in time with the song and restarted by its notes, ducks with a
//! length and more than one trigger, and vowels: read from rendered stems.
mod common;

use serde_json::{Value, json};
use std::{f64::consts::TAU, fs, path::Path};

const RATE: f64 = 48_000.;

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

fn new(dir: &Path, bpm: f64, layers: Value) {
    let score = json!({"title":"In time","bpm":bpm,"beats":16,"layers":layers});
    cli(dir, &["new", "p", &score.to_string()], true);
}

fn edit(dir: &Path, ops: Value) -> Value {
    cli(dir, &["edit", "p", &ops.to_string()], true)
}

fn refused(dir: &Path, ops: Value) -> String {
    let reply = cli(dir, &["edit", "p", &ops.to_string()], false);
    reply["error"].as_str().unwrap().to_owned()
}

/// The left side of one stem.
fn stem(dir: &Path, id: &str) -> Vec<f64> {
    let out = tempfile::tempdir_in(dir).unwrap();
    let print = out.path().join("print");
    cli(dir, &["render", "p", print.to_str().unwrap()], true);
    fs::read(print.join("stems").join(format!("{id}.wav"))).unwrap()[44..]
        .as_chunks::<6>()
        .0
        .iter()
        .map(|w| f64::from(i32::from_le_bytes([0, w[0], w[1], w[2]]) >> 8) / 8_388_608.)
        .collect()
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

/// A steady sine whose level the LFO moves, so that dividing by the same
/// sound without it gives the LFO's value.
fn steady(dir: &Path, bpm: f64, rows: &Value) {
    new(dir, bpm, json!([{"id":"tone","voice":"round","gain":0.4}]));
    edit(
        dir,
        json!([{"op":"set","layer":"tone","values":{"osc_wave":"sine","drive":0,"detune_cents":0,
                "attack_ms":1,"release_ms":400,"lfo_target":"level","lfo_depth":0,"cutoff_hz":16000}},
               {"op":"performance","layer":"tone","performance":{"drift":0,"scoop":0,"stable":true}},
               {"op":"notes","layer":"tone","rows":rows}]),
    );
}

/// The LFO's value, -1..1, over 4 ms from each of these seconds.
fn values(dry: &[f64], wet: &[f64], depth: f64, at: &[f64]) -> Vec<f64> {
    at.iter()
        .map(|t| {
            let i = (t * RATE) as usize;
            let gain = rms(&wet[i..i + 192]) / rms(&dry[i..i + 192]);
            1. - 2. * (1. - gain) / depth
        })
        .collect()
}

const PLAYED: &str = r#"{"drift":0,"scoop":0,"stable":true,"lfo_restart":true,"lfo_start":0.75}"#;

fn restarting() -> Value {
    json!({"op":"performance","layer":"tone","performance":serde_json::from_str::<Value>(PLAYED).unwrap()})
}

fn ride(beats: f64) -> Value {
    json!({"op":"set","layer":"tone","values":{"lfo_depth":0.8,"lfo_sync_beats":beats}})
}

#[test]
fn a_synced_lfo_keeps_its_place_through_steps_and_ramps_of_tempo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    steady(dir, 140., &json!([[0, 16, 81, 100]]));
    edit(
        dir,
        json!({"op":"tempo","bpm":140,"tempo_map":[{"beat":3.3,"bpm":95},
               {"beat":6,"bpm":95,"curve":"ramp"},{"beat":13,"bpm":180}]}),
    );
    // Where each beat falls.
    let seconds = |beat: f64| {
        // Steps are exact; the ramp is linear in beats, so dt = 60 db / bpm(b).
        let mut t = beat.min(3.3) * 60. / 140.;
        t += (beat.min(6.) - 3.3).max(0.) * 60. / 95.;
        let slope = (180. - 95.) / 7.;
        let ridden = (beat.min(13.) - 6.).max(0.);
        t += 60. / slope * ((95. + slope * ridden) / 95.).ln();
        t + (beat - 13.).max(0.) * 60. / 180.
    };
    let dry = stem(dir, "tone");
    edit(dir, ride(0.75));
    let wet = stem(dir, "tone");
    let beats: Vec<f64> = (1..150).map(|i| f64::from(i) * 0.105).collect();
    let at: Vec<f64> = beats.iter().map(|&b| seconds(b) - 0.002).collect();
    for (beat, got) in beats.iter().zip(values(&dry, &wet, 0.8, &at)) {
        let expected = (TAU * beat / 0.75).sin();
        assert!(
            (got - expected).abs() < 0.06,
            "beat {beat}: {got} for {expected}"
        );
    }
}

#[test]
fn each_note_starts_the_lfo_again_and_connected_ones_do_not() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let starts = [0., 0.9, 2.15, 3.4, 5.05, 7.7];
    let rows: Vec<Value> = starts.iter().map(|b| json!([b, 0.8, 81, 100])).collect();
    steady(dir, 140., &json!(rows));
    let dry = stem(dir, "tone");
    edit(dir, json!([ride(0.5), restarting()]));
    let wet = stem(dir, "tone");
    let beat = 60. / 140.;
    for start in starts {
        for quarter in [0.5, 1.5, 2.5] {
            // Past the old note's release only roughly: they share the LFO.
            let phase = 0.75 + quarter / 2.;
            let t = (start + quarter * 0.25) * beat - 0.002;
            let got = values(&dry, &wet, 0.8, &[t])[0];
            let expected = (TAU * phase).sin();
            assert!(
                (got - expected).abs() < 0.08,
                "{start}+{quarter}: {got} for {expected}"
            );
        }
    }
    // Joined by legato, the second note leaves the LFO alone.
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    steady(dir, 140., &json!([[0, 0.7, 81, 100], [0.7, 2, 81, 100]]));
    let mut played = restarting();
    played["performance"]["legato"] = json!(true);
    edit(dir, played.clone());
    let dry = stem(dir, "tone");
    edit(dir, ride(1.));
    let wet = stem(dir, "tone");
    for b in [0.4, 0.9, 1.3, 2.2] {
        let got = values(&dry, &wet, 0.8, &[b * beat - 0.002])[0];
        let expected = (TAU * (0.75 + b)).sin();
        assert!((got - expected).abs() < 0.06, "{b}: {got} for {expected}");
    }
}

#[test]
fn a_restart_under_a_ringing_note_does_not_click() {
    let steepest = |x: &[f64]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f64::max);
    for wave in ["sine", "triangle", "square", "sample_hold", "smooth_random"] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // A second, silent-as-can-be note restarts the LFO while one rings.
        steady(
            dir,
            120.,
            &json!([[0, 8, 57, 100], [1.37, 0.1, 58, 1], [3.11, 0.1, 58, 1]]),
        );
        let dry = steepest(&stem(dir, "tone"));
        edit(
            dir,
            json!([ride(1.), restarting(), {"op":"set","layer":"tone","param":"lfo_wave","value":wave}]),
        );
        let wet = steepest(&stem(dir, "tone"));
        assert!(wet < dry * 1.35, "{wave}: {wet} against {dry}");
    }
}

#[test]
fn leaving_the_sync_goes_on_at_the_rate_in_hz_and_too_fast_is_held_and_said() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    steady(dir, 120., &json!([[0, 16, 93, 100]]));
    let dry = stem(dir, "tone");
    edit(
        dir,
        json!([{"op":"set","layer":"tone","values":{"lfo_depth":0.8,"lfo_hz":3}},
        {"op":"lane","layer":"tone","lane":{"param":"lfo_sync_beats","points":[
            {"beat":0,"value":1,"curve":"hold"},{"beat":4.25,"value":0}]}}]),
    );
    let wet = stem(dir, "tone");
    for t in [0.6, 1.3, 2.05, 2.3, 3.1, 5.2] {
        let cycles = if t < 2.125 {
            t * 2.
        } else {
            4.25 + (t - 2.125) * 3.
        };
        let got = values(&dry, &wet, 0.8, &[t - 0.002])[0];
        assert!((got - (TAU * cycles).sin()).abs() < 0.06, "{t}: {got}");
    }
    edit(
        dir,
        json!({"op":"remove_lane","layer":"tone","param":"lfo_sync_beats"}),
    );
    let reply = edit(dir, ride(0.05));
    assert_eq!(
        reply["warnings"],
        json!([
            "op 0 (tone): lfo_sync_beats 0.05 is 40 Hz at 120 BPM; an LFO turns at most 30 times a second"
        ])
    );
    let wet = stem(dir, "tone");
    let at: Vec<f64> = (0..240).map(|i| 1. + f64::from(i) * 0.005).collect();
    let rises = values(&dry, &wet, 0.8, &at)
        .windows(2)
        .filter(|w| w[0] < 0. && w[1] >= 0.)
        .count();
    assert!((35..=37).contains(&rises), "{rises} turns in 1.2 seconds");
}

#[test]
fn start_needs_restart_and_an_idle_sync_is_said() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    steady(dir, 120., &json!([[0, 4, 60, 100]]));
    let why = refused(
        dir,
        json!({"op":"performance","layer":"tone","performance":{"lfo_start":0.5}}),
    );
    assert!(
        why.contains("performance.lfo_start requires lfo_restart"),
        "{why}"
    );
    let reply = edit(
        dir,
        json!({"op":"set","layer":"tone","param":"lfo_sync_beats","value":0.5}),
    );
    assert_eq!(
        reply["warnings"],
        json!([
            "op 0 (tone): lfo_sync_beats has no effect here; lfo_depth is 0, so the LFO it times moves nothing"
        ])
    );
}

/// Milliseconds after `at` seconds during which the bed is 6 dB down or more.
fn down(dry: &[f64], wet: &[f64], at: f64) -> f64 {
    (0..150)
        .filter(|i| {
            let i = ((at + f64::from(*i) * 0.002) * RATE) as usize;
            rms(&wet[i..i + 96]) < 0.5 * rms(&dry[i..i + 96])
        })
        .count() as f64
        * 2.
}

fn bed(dir: &Path, decay: f64) {
    new(
        dir,
        120.,
        json!([{"id":"kick","voice":"thump","gain":0.6},{"id":"snare","voice":"rim","gain":0.6},
               {"id":"pad","voice":"velvet","gain":0.3},{"id":"ghost","voice":"tick","gain":0.6},{"id":"hidden","voice":"group"}]),
    );
    edit(
        dir,
        json!([{"op":"set","layer":"kick","param":"decay_ms","value":decay},
        {"op":"set","layer":"pad","values":{"lfo_depth":0}},
        {"op":"notes","layer":"kick","rows":[[2,0.5,33,120]]},
        {"op":"notes","layer":"snare","rows":[[4,0.5,57,120]]},
        {"op":"notes","layer":"ghost","rows":[[6,0.1,80,1]]},
        {"op":"notes","layer":"pad","rows":[[0,10,[60],100]]}]),
    );
}

#[test]
fn a_duck_with_a_length_ignores_how_long_its_triggers_ring() {
    let mut lengths = vec![];
    for decay in [40., 600.] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        bed(dir, decay);
        let dry = stem(dir, "pad");
        let duck = |extra: Value| {
            let mut settings = json!({"layer":"kick","drop_db":24,"attack_ms":1,"release_ms":20});
            for (k, v) in extra.as_object().unwrap() {
                settings[k] = v.clone();
            }
            json!({"op":"duck","layer":"pad","settings":settings})
        };
        edit(dir, duck(json!({"also":["snare"],"length_ms":60})));
        let wet = stem(dir, "pad");
        let [kick, snare] = [1., 2.].map(|t| down(&dry, &wet, t));
        for ms in [kick, snare] {
            assert!((66. ..=84.).contains(&ms), "decay {decay}: {ms} ms");
        }
        assert!((kick - snare).abs() <= 4.);
        assert_eq!(down(&dry, &wet, 3.), 0.);
        lengths.push(kick);
        // Without a length the sound decides, and either trigger does.
        edit(dir, duck(json!({"also":["snare"]})));
        let both = stem(dir, "pad");
        edit(dir, duck(json!({})));
        let one = stem(dir, "pad");
        assert_eq!(down(&dry, &both, 1.), down(&dry, &one, 1.));
        assert!(down(&dry, &both, 2.) > 20.);
        assert_eq!(down(&dry, &one, 2.), 0.);
    }
    assert_eq!(lengths[0], lengths[1]);
}

#[test]
fn a_trigger_in_a_muted_group_ducks_unheard_and_a_muted_one_does_not() {
    for (extra, name) in [
        (json!({}), "by its sound"),
        (json!({"length_ms":60}), "by its notes"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        bed(dir, 100.);
        edit(
            dir,
            json!([{"op":"modify","layer":"ghost","index":0,"note":{"beat":6,"len":0.1,"key":80,"vel":120}},
                   {"op":"group","layers":["ghost"],"group":"hidden"},
                   {"op":"set","layer":"hidden","param":"mute","value":true}]),
        );
        let dry = stem(dir, "pad");
        assert!(stem(dir, "hidden").iter().all(|&x| x == 0.), "{name}");
        let mut settings = json!({"layer":"ghost","drop_db":24,"attack_ms":1,"release_ms":20});
        for (k, v) in extra.as_object().unwrap() {
            settings[k] = v.clone();
        }
        edit(dir, json!({"op":"duck","layer":"pad","settings":settings}));
        assert!(down(&dry, &stem(dir, "pad"), 3.) > 10., "{name}");
        edit(
            dir,
            json!({"op":"set","layer":"ghost","param":"mute","value":true}),
        );
        assert!(stem(dir, "pad") == dry, "{name}");
    }
}

#[test]
fn a_duck_refuses_triggers_it_cannot_hear() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    bed(dir, 100.);
    let duck = |also: Value| {
        json!({"op":"duck","layer":"pad","settings":{"layer":"kick","also":also,
               "drop_db":12,"attack_ms":1,"release_ms":20}})
    };
    for (also, why) in [
        (json!(["nobody"]), "duck.also[0] must name another layer"),
        (
            json!(["snare", "pad"]),
            "duck.also[1] must name another layer",
        ),
        (json!(["hidden"]), "duck.also[0] cannot be a group"),
        (json!(["kick"]), "duck.also[0]: kick is named twice"),
        (
            json!(["snare", "snare"]),
            "duck.also[1]: snare is named twice",
        ),
    ] {
        let got = refused(dir, duck(also));
        assert!(got.contains(why), "{got}");
    }
    edit(dir, duck(json!(["snare"])));
    let why = refused(dir, json!({"op":"remove_layer","layer":"snare"}));
    assert!(
        why.contains("duck.also[0] must name another layer"),
        "{why}"
    );
}

#[test]
fn a_vowel_lane_speaks_and_without_a_mix_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    new(
        dir,
        120.,
        json!([{"id":"tone","voice":"velvet","gain":0.2}]),
    );
    edit(
        dir,
        json!([{"op":"set","layer":"tone","values":{"osc_wave":"saw","cutoff_hz":12000,"lfo_depth":0,"detune_cents":0}},
               {"op":"notes","layer":"tone","rows":[[0,10,45,100]]}]),
    );
    let reply = edit(
        dir,
        json!({"op":"set","layer":"tone","param":"vowel_sound","value":0.5}),
    );
    assert_eq!(
        reply["warnings"],
        json!(["op 0 (tone): vowel_sound has no effect here; no vowel_mix lets it be heard"])
    );
    edit(
        dir,
        json!([{"op":"set","layer":"tone","param":"vowel_mix","value":1},
        {"op":"lane","layer":"tone","lane":{"param":"vowel_sound","points":[
            {"beat":0,"value":0,"curve":"hold"},{"beat":4,"value":0.5}]}}]),
    );
    let x = stem(dir, "tone");
    // Strength of the harmonic of A2 nearest to a frequency.
    let near = |from: f64, hz: f64| {
        let hz = (hz / 110.).round() * 110.;
        let a = (from * RATE) as usize;
        let (mut re, mut im) = (0., 0.);
        for i in 0..24_000 {
            let w = 0.5 - 0.5 * (TAU * i as f64 / 24_000.).cos();
            let p = TAU * hz * i as f64 / RATE;
            re += w * x[a + i] * p.cos();
            im += w * x[a + i] * p.sin();
        }
        20. * re.hypot(im).log10()
    };
    // "a" is strong where "i" is hollow, and the other way round.
    assert!(near(0.5, 1090.) > near(3., 1090.) + 10.);
    assert!(near(3., 2290.) > near(3., 1210.) + 6.);
    assert!(near(0.5, 770.) > near(0.5, 1650.) + 10.);
}

#[test]
fn a_sloping_sync_keeps_the_same_place_under_a_tempo_map() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    steady(dir, 120., &json!([[0, 16, 81, 100]]));
    let dry = stem(dir, "tone");
    edit(
        dir,
        json!([{"op":"set","layer":"tone","param":"lfo_depth","value":0.8},
        {"op":"lane","layer":"tone","lane":{"param":"lfo_sync_beats","points":[
            {"beat":0,"value":1},{"beat":4,"value":0.0625},{"beat":4.001,"value":0.5}]}}]),
    );
    let plain = stem(dir, "tone");
    edit(
        dir,
        json!({"op":"tempo","bpm":120,"tempo_map":[{"beat":15.9,"bpm":121}]}),
    );
    let mapped = stem(dir, "tone");
    let at: Vec<f64> = (0..100).map(|i| 0.1 + f64::from(i) * 0.05).collect();
    let [a, b] = [&plain, &mapped].map(|wet| values(&dry, wet, 0.8, &at));
    for ((t, a), b) in at.iter().zip(a).zip(b) {
        // Inside the slope a slice holds one rate; after it nothing is left.
        let within = if *t < 2.1 { 0.35 } else { 0.03 };
        assert!((a - b).abs() < within, "{t}: {a} and {b}");
    }
}

#[test]
fn a_tempo_a_slope_an_idle_rate_and_a_bed_that_never_strikes_are_said() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    bed(dir, 100.);
    let said = |ops: Value| edit(dir, ops)["warnings"].clone();
    let set = json!({"op":"set","layer":"pad","values":{"lfo_depth":0.8,"lfo_sync_beats":0.1}});
    assert_eq!(said(set), Value::Null);
    assert_eq!(
        said(json!({"op":"tempo","bpm":200})),
        json!([
            "op 0 (pad): lfo_sync_beats 0.1 is 33.33 Hz at 200 BPM; an LFO turns at most 30 times a second"
        ])
    );
    assert_eq!(said(json!({"op":"tempo","bpm":120})), Value::Null);
    assert_eq!(
        said(json!({"op":"set","layer":"pad","param":"lfo_hz","value":9})),
        json!([
            "op 0 (pad): lfo_hz has no effect here; lfo_sync_beats times this LFO; change or remove what sets it"
        ])
    );
    let slope = |curve: &str| {
        json!({"op":"lane","layer":"pad","lane":{"param":"lfo_sync_beats","points":[
            {"beat":0,"value":0,"curve":curve},{"beat":4,"value":1}]}})
    };
    // Neither a slower tempo, nor a fast one where the turns are long, nor one
    // on the last barline is to blame; a change undone in the batch hides none.
    let sync = |v: f64| json!({"op":"set","layer":"pad","param":"lfo_sync_beats","value":v});
    let remove = || json!({"op":"remove_lane","layer":"pad","param":"lfo_sync_beats"});
    let tempo = |bpm: f64, map: Value| json!({"op":"tempo","bpm":bpm,"tempo_map":map});
    edit(dir, json!([remove(), sync(0.05)]));
    assert_eq!(said(tempo(110., json!([]))), Value::Null);
    edit(dir, json!([tempo(120., json!([])), sync(0.1)]));
    assert_eq!(
        said(tempo(120., json!([{"beat":16,"bpm":300}]))),
        Value::Null
    );
    let batch = json!([sync(0.3), sync(0.1), tempo(200., json!([]))]);
    assert!(said(batch)[0].as_str().unwrap().starts_with("op 2 (pad)"));
    edit(dir, tempo(120., json!([])));
    let two = json!({"op":"lane","layer":"pad","lane":{"param":"lfo_sync_beats","points":[
        {"beat":0,"value":0.1,"curve":"hold"},{"beat":4,"value":1}]}});
    edit(dir, two);
    assert_eq!(
        said(tempo(120., json!([{"beat":8,"bpm":200}]))),
        Value::Null
    );
    edit(dir, json!([tempo(120., json!([])), remove()]));
    let rate = json!({"op":"set","layer":"pad","param":"lfo_hz","value":7});
    assert!(
        said(json!([rate, sync(0.5)]))[0]
            .as_str()
            .unwrap()
            .starts_with("op 0 (pad): lfo_hz")
    );
    assert!(
        said(slope("linear"))[0]
            .as_str()
            .unwrap()
            .contains("use the hold curve there")
    );
    assert_eq!(said(slope("hold")), Value::Null);
    edit(
        dir,
        json!([{"op":"add_layer","id":"wind","voice":"poly"},
               {"op":"continuous","layer":"wind","settings":{"color":"pink","seed":7}}]),
    );
    let duck = |also: Value| {
        json!({"op":"duck","layer":"pad","settings":{"layer":"wind","also":also,"drop_db":12,
               "attack_ms":1,"release_ms":20,"length_ms":50}})
    };
    assert!(
        said(duck(json!([])))[0]
            .as_str()
            .unwrap()
            .contains("no trigger has any")
    );
    assert_eq!(said(duck(json!(["kick"]))), Value::Null);
    let mut by_sound = duck(json!([]));
    by_sound["settings"]
        .as_object_mut()
        .unwrap()
        .remove("length_ms");
    assert_eq!(said(json!([duck(json!([])), by_sound])), Value::Null);
}

#[test]
fn a_clip_strikes_where_it_starts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    bed(dir, 100.);
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + 96_000_u32).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data");
    wav.extend(96_000_u32.to_le_bytes());
    wav.resize(44 + 96_000, 0);
    fs::write(dir.join("in.wav"), wav).unwrap();
    let asset = cli(dir, &["audio", "import", "p", "in.wav"], true);
    edit(
        dir,
        json!([{"op":"add_layer","id":"tape","voice":"audio"},
        {"op":"clip","layer":"tape","change":{"action":"add","clip":{
            "source":asset["source"],"converted":asset["converted"],"start":1.5,"to":1}}}]),
    );
    let dry = stem(dir, "pad");
    edit(
        dir,
        json!({"op":"duck","layer":"pad","settings":{"layer":"tape","drop_db":24,
               "attack_ms":1,"release_ms":20,"length_ms":60}}),
    );
    let wet = stem(dir, "pad");
    assert!((66. ..=84.).contains(&down(&dry, &wet, 1.5)));
    assert_eq!(down(&dry, &wet, 2.), 0.);
}

/// The loudest moment above 700 Hz, in full scale units, after the first 0.2 s.
fn highs(x: &[f64]) -> f64 {
    let mut x = x.to_vec();
    for q in [0.541, 1.307] {
        let w = TAU * 700. / RATE;
        let a = w.sin() / (2. * q);
        let (b, c) = ((1. + w.cos()) / 2., w.cos());
        let [mut x1, mut x2, mut y1, mut y2] = [0.; 4];
        for v in &mut x {
            let y = (b * (*v - 2. * x1 + x2) + 2. * c * y1 - (1. - a) * y2) / (1. + a);
            (x2, x1, y2, y1) = (x1, *v, y1, y);
            *v = y;
        }
    }
    x[9600..].iter().fold(0., |m, v| m.max(v.abs()))
}

#[test]
fn a_timed_duck_does_not_tick_on_a_deep_sine_and_a_fast_one_is_said() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    new(
        dir,
        140.,
        json!([{"id":"kick","voice":"thump","gain":0.6},{"id":"sub","voice":"round","gain":0.5}]),
    );
    edit(
        dir,
        json!([{"op":"set","layer":"sub","values":{"osc_wave":"sine","lfo_depth":0,"drive":0,
                "detune_cents":0,"release_ms":300}},
        {"op":"notes","layer":"kick","rows":[[0,0.5,34,112],[1,0.5,34,112],[2.1,0.5,34,112],[3.3,0.5,34,112],[4.45,0.5,34,112]]},
        {"op":"notes","layer":"sub","rows":[[0,8,29,100]]}]),
    );
    let ducked = |attack: f64, length: bool| {
        let mut settings = json!({"layer":"kick","drop_db":12,"attack_ms":attack,"release_ms":60});
        if length {
            settings["length_ms"] = json!(60);
        }
        let reply = edit(dir, json!({"op":"duck","layer":"sub","settings":settings}));
        (reply["warnings"].clone(), stem(dir, "sub"))
    };
    let dry = stem(dir, "sub");
    let level = dry.iter().fold(0., |m: f64, v| m.max(v.abs()));
    let (said, soft) = ducked(5., true);
    assert_eq!(said, Value::Null);
    let (said, fast) = ducked(1., false);
    assert!(
        said[0]
            .as_str()
            .unwrap()
            .contains("attack_ms below 15 can tick")
    );
    // At least 60 dB under the tone, and 20 under what the fast fall leaves.
    assert!(highs(&soft) < level / 1000., "{} of {level}", highs(&soft));
    assert!(
        highs(&soft) < highs(&fast) / 10.,
        "{} {}",
        highs(&soft),
        highs(&fast)
    );
    // Down by the time the drum is heard.
    let at = (60. / 140. * RATE) as usize;
    let near = |x: &[f64]| rms(&x[at + 96..at + 1200]);
    assert!(
        near(&soft) < near(&dry) * 0.3,
        "{}",
        near(&soft) / near(&dry)
    );
    let first = rms(&soft[240..1200]) / rms(&dry[240..1200]);
    assert!(first < 0.3, "a hit at the very start: {first}");
    // The notes may come after the duck in a batch, and a return can tick too.
    let reply = edit(
        dir,
        json!([{"op":"add_layer","id":"low","voice":"round"},
        {"op":"duck","layer":"low","settings":{"layer":"kick","drop_db":12,"attack_ms":5,
            "release_ms":1,"length_ms":60}},
        {"op":"notes","layer":"low","rows":[[0,4,30,90]]}]),
    );
    assert_eq!(
        reply["warnings"],
        json!(["op 1 (low): release_ms below 5 can tick on notes this low; use 5 or more"])
    );
}
