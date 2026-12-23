//! Turning what already sounds: releases, noise filters, lines with one point,
//! and wobbles in beats under a changing tempo.
use super::*;

/// One layer at 120 BPM over `beats`, with these fields of its own.
fn solo(voice: &str, beats: f64, extra: serde_json::Value) -> Project {
    let mut layer = json!({"id": "lead", "voice": voice, "gain": 0.5, "pan": 0, "space": 0,
        "tone": 0.4, "mute": false, "notes": [], "automation": []});
    for (key, value) in extra.as_object().unwrap() {
        layer[key] = value.clone();
    }
    let project = json!({"version": 1, "title": "Turned", "bpm": 120, "beats": beats, "seed": 0,
        "layers": [layer]});
    let project: Project = serde_json::from_value(project).unwrap();
    project.validate().unwrap();
    project
}

fn run(voice: &mut LayerVoice, frames: usize) -> Vec<[f32; 2]> {
    let mut out = vec![[0.; 2]; frames];
    voice.process(&mut out);
    out
}

fn loudest(x: &[[f32; 2]]) -> f32 {
    x.iter().flatten().fold(0., |top, x| top.max(x.abs()))
}

fn synth(extra: serde_json::Value) -> serde_json::Value {
    let mut synth = json!({"drive": 0, "detune_cents": 0, "lfo_hz": 1, "lfo_depth": 0, "lfo_target": "filter", "lfo_wave": "sine",
        "attack_ms": 5, "release_ms": 1000});
    for (key, value) in extra.as_object().unwrap() {
        synth[key] = value.clone();
    }
    synth
}

/// A note that has been let go rings out as it began to; the next one takes the
/// new release. Else it would stop at once, or come back from silence.
#[test]
fn a_release_turned_under_a_ringing_note_neither_cuts_nor_revives_it() {
    let project = solo(
        "round",
        4.,
        json!({"synth": synth(json!({})), "notes": [
            {"beat": 0, "len": 0.5, "key": 57, "vel": 120}, {"beat": 3, "len": 0.5, "key": 57, "vel": 120}]}),
    );
    let still = opening_of(&project, 150_000);
    for (at, ms) in [(36_000, 400.), (59_500, 2000.)] {
        let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
        run(&mut voice, at);
        voice.set(Setting::Field(Field::ReleaseMs), ms);
        let after = run(&mut voice, 72_000 - at);
        let far = apart(&still[at..72_000], &after);
        assert!(far < 1e-6, "{ms} ms at {at}: {far}");
        // The next note is let go at 84 000 and rings for as long as was said.
        let next = run(&mut voice, 120_000);
        let end = 12_000 + (ms * 48.) as usize;
        assert!(loudest(&next[end - 4000..end - 2000]) > 1e-3, "{ms} ms");
        assert!(loudest(&next[end + 5000..end + 7000]) < 1e-4, "{ms} ms");
    }
}

fn opening_of(project: &Project, frames: usize) -> Vec<[f32; 2]> {
    run(&mut LayerVoice::prepare(project, "lead").unwrap(), frames)
}

/// Zero is no filter, not a very low one: it is faded in and out over 4 ms, as
/// a line does it.
#[test]
fn a_noise_filter_turned_through_zero_fades() {
    let bed = |lanes: serde_json::Value| {
        let continuous = json!({"color": "white", "seed": 7});
        solo(
            "poly",
            2.,
            json!({"continuous": continuous, "lanes": lanes}),
        )
    };
    for (param, hz) in [
        (Param::NoiseLowpassHz, 30.),
        (Param::NoiseHighpassHz, 3000.),
    ] {
        let setting = Setting::Lane(param);
        for (from, to) in [(0., hz), (hz, 0.)] {
            let held =
                |v: f64| bed(json!([{"param": param.id(), "points": [{"beat": 0, "value": v}]}]));
            let (before, there) = (opening_of(&held(from), 8000), opening_of(&held(to), 8000));
            let mut voice = LayerVoice::prepare(&held(from), "lead").unwrap();
            let mut got = run(&mut voice, 4000);
            voice.set(setting, to as f32);
            got.extend(run(&mut voice, 4000));
            let first = (got[4000][0] - before[4000][0]).abs();
            let whole = apart(&before[4000..4200], &there[4000..4200]);
            assert!(
                first < 0.05 * whole,
                "{param:?} {from} to {to}: {first} of {whole}"
            );
            // And it gets there: the filters forget where they came from.
            let far = apart(&got[7500..], &there[7500..]);
            assert!(
                far < 0.1 * whole,
                "{param:?} {from} to {to}: {far} of {whole}"
            );
        }
    }
}

/// A line with one point on a setting that has a field too: an edit moves its
/// point, so a hand shifts it.
#[test]
fn a_line_with_one_point_can_be_shifted() {
    for (voice, param, value, by, times) in [
        ("round", Param::Gain, 0.5, 0.5, true),
        ("round", Param::Pan, 0.2, -0.6, false),
        ("round", Param::CutoffHz, 900., 3., true),
        ("velvet", Param::PulseWidth, 0.3, 0.3, false),
        ("velvet", Param::Thickness, 0.3, 0.5, false),
        ("poly", Param::Tone, 0.2, 0.9, false),
        ("thump", Param::TuneSemitones, 2., 5., false),
    ] {
        let of = |value: f64| {
            let mut extra = json!({"notes": [{"beat": 0, "len": 1, "key": 50, "vel": 90}],
                "lanes": [{"param": param.id(), "points": [{"beat": 0, "value": value}]}]});
            if let Some(synth) = crate::model::Synth::for_voice(voice) {
                extra["synth"] = serde_json::to_value(synth).unwrap();
            }
            solo(voice, 2., extra)
        };
        let project = of(value);
        assert_eq!(Setting::Lane(param).read(&project.layers[0]), None);
        let there = if times { value * by } else { value + by };
        let expected = opening_of(&of(there.min(param.spec().max)), 40_000);
        let mut voice_ = LayerVoice::prepare(&project, "lead").unwrap();
        voice_.shift(param, by as f32, times);
        let far = apart(&expected, &run(&mut voice_, 40_000));
        assert!(far < 3e-5, "{param:?} on {voice}: {far}");
        assert!(
            apart(&expected, &opening_of(&project, 40_000)) > 1e-3,
            "{param:?}"
        );
        let mut voice_ = LayerVoice::prepare(&project, "lead").unwrap();
        voice_.shift(param, by as f32, times);
        voice_.shift(param, if times { 1. } else { 0. }, times);
        same(
            &opening_of(&project, 40_000),
            &run(&mut voice_, 40_000),
            "let go",
        );
    }
}

/// Beats are as long as the tempo makes them, for a hand as in the score.
#[test]
fn a_wobble_in_beats_turned_under_a_changing_tempo_keeps_the_beat() {
    let of = |points: Option<serde_json::Value>| {
        let mut extra = json!({"synth": synth(json!({"cutoff_hz": 1000, "lfo_depth": 0.8})),
            "notes": [{"beat": 0, "len": 8, "key": 60, "vel": 100}]});
        if let Some(points) = points {
            extra["lanes"] = json!([{"param": "lfo_sync_beats", "points": points}]);
        }
        let mut json = serde_json::to_value(solo("poly", 8., extra)).unwrap();
        json["tempo_map"] =
            json!([{"beat": 2, "bpm": 60, "curve": "ramp"}, {"beat": 4, "bpm": 90}]);
        let project: Project = serde_json::from_value(json).unwrap();
        project.validate().unwrap();
        project
    };
    let still = |beats: f64| Some(json!([{"beat": 0, "value": beats}]));
    let line = |a: f64, b: f64| {
        Some(json!([{"beat": 0, "value": a, "curve": "hold"}, {"beat": 3, "value": b}]))
    };
    let sync = Setting::Lane(Param::LfoSyncBeats);
    let frames = 200_000;
    let expected = opening_of(&of(still(0.5)), frames);
    for project in [of(None), of(still(1.)), of(still(0.))] {
        assert!(apart(&expected, &opening_of(&project, frames)) > 1e-2);
        let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
        voice.set(sync, 0.5);
        let far = apart(&expected, &run(&mut voice, frames));
        assert!(far < 3e-5, "{far}");
        // To nothing and back, the rate in Hz takes over in between.
        voice.set(sync, 0.);
        assert!(loudest(&run(&mut voice, 1000)).is_finite());
    }
    let mut voice = LayerVoice::prepare(&of(line(1., 0.5)), "lead").unwrap();
    voice.shift(Param::LfoSyncBeats, 0.5, false);
    let far = apart(
        &opening_of(&of(line(1.5, 1.)), frames),
        &run(&mut voice, frames),
    );
    assert!(far < 3e-5, "a line: {far}");
}

/// A gesture with one point says the same as such a line, and is as steady.
#[test]
fn a_wobble_in_beats_from_a_gesture_with_one_point_is_the_renderers() {
    let extra = json!({"synth": synth(json!({"cutoff_hz": 1000, "lfo_depth": 0.8})),
        "notes": [{"beat": 0, "len": 8, "key": 60, "vel": 100}],
        "gestures": [{"id": "hand", "points": [{"beat": 0, "value": 0.5}],
            "links": [{"param": "lfo_sync_beats", "from": 0, "to": 1}]}]});
    let mut json = serde_json::to_value(solo("poly", 8., extra)).unwrap();
    json["tempo_map"] = json!([{"beat": 2, "bpm": 60}]);
    let project: Project = serde_json::from_value(json).unwrap();
    project.validate().unwrap();
    let sync = Setting::Lane(Param::LfoSyncBeats);
    assert_eq!(sync.read(&project.layers[0]), Some(0.5));
    let expected = oracle(&project, "lead");
    same(
        &expected,
        &opening_of(&project, expected.len()),
        "a gesture",
    );
}

/// A second LFO at rest has a phase all the same.
#[test]
fn a_second_lfo_turned_before_it_is_raised_is_in_time() {
    let extra = json!({"cutoff_hz": 1000, "lfo2_hz": 1, "lfo2_depth": 0, "lfo2_target": "filter"});
    let project = solo(
        "poly",
        4.,
        json!({"synth": synth(extra), "notes": [{"beat": 0, "len": 4, "key": 60, "vel": 100}]}),
    );
    let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
    run(&mut voice, 12_000);
    voice.set(Setting::Field(Field::Lfo2Hz), 1.5);
    run(&mut voice, 12_000);
    voice.set(Setting::Field(Field::Lfo2Depth), 0.8);
    run(&mut voice, 1);
    // Half a second at 1.5 Hz: three quarters round, all the way down.
    let octaves = voice.filter().unwrap().lfo_octaves;
    assert!(octaves < -0.5, "{octaves}");
}

/// Taking hold of a pulse width where it is changes nothing at once: its sway,
/// which a width that was asked for has less of, goes over a tenth of a second.
#[test]
fn a_pulse_width_taken_where_it_is_does_not_jump() {
    for (voice, drift) in [("poly", 0.), ("velvet", 0.), ("poly", 0.5)] {
        let mut own = synth(json!({"cutoff_hz": 16000}));
        if voice == "velvet" {
            (own["thickness"], own["pwm"]) = (0.5.into(), 0.3.into());
        }
        let extra = json!({"synth": own,
            "performance": {"drift": drift, "scoop": 0},
            "notes": [{"beat": 0, "len": 4, "key": 45, "vel": 110}]});
        let project = solo(voice, 4., extra);
        let width = Setting::Lane(Param::PulseWidth);
        let from = width.read(&project.layers[0]).unwrap();
        let mut voice_ = LayerVoice::prepare(&project, "lead").unwrap();
        for at in 1..9 {
            run(&mut voice_, 4_800);
            let still = run(&mut voice_.clone(), 9_600);
            let mut taken = voice_.clone();
            taken.set(width, from as f32);
            let taken = run(&mut taken, 9_600);
            let far = apart(&still[..64], &taken[..64]);
            assert!(far < 1e-3, "{voice}, drift {drift}, {at}: {far}");
            assert!(
                sharper(&taken, &[still]) < 1.3,
                "{voice}, drift {drift}, {at}"
            );
        }
    }
}

/// The FM amount has a field and a lane. The one turned last is heard.
#[test]
fn the_fm_amount_turned_last_is_heard() {
    let of = |fm: f64| {
        let extra = json!({"performance": {"fm_index": fm},
            "notes": [{"beat": 0, "len": 2, "key": 60, "vel": 100}]});
        solo("poly", 2., extra)
    };
    let (lane, field) = (
        Setting::Lane(Param::FmIndex),
        Setting::Field(Field::FmIndex),
    );
    for (turns, there) in [
        ([(lane, 0.1), (field, 1.5)], of(1.5)),
        ([(field, 1.5), (lane, 0.1)], with(&of(0.5), lane, 0.1)),
        ([(lane, 0.1), (field, 0.)], of(0.)),
    ] {
        let mut voice = LayerVoice::prepare(&of(0.5), "lead").unwrap();
        turns.iter().for_each(|&(s, v)| voice.set(s, v));
        same(
            &opening_of(&there, 20_000),
            &run(&mut voice, 20_000),
            "last",
        );
    }
    // A line in the score wins over the field, as it does in a render.
    let line = with(&of(0.5), lane, 0.7);
    let mut voice = LayerVoice::prepare(&line, "lead").unwrap();
    voice.set(field, 1.5);
    same(&opening_of(&line, 20_000), &run(&mut voice, 20_000), "line");
}
