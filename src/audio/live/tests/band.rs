//! Layers that play inside another voice: in a group, or as what ducks one.
use super::*;

/// A kick, a tape, a bass under both, and a pad with the tape in a group that
/// has effects of its own and is ducked as well. Two seconds and the tail.
fn band() -> Project {
    let hash = "0".repeat(64);
    let note =
        |beat: f64, len: f64, key: u8| json!({"beat": beat, "len": len, "key": key, "vel": 80});
    let kicks: Vec<_> = (0..4).map(|b| note(f64::from(b), 0.25, 36)).collect();
    let layer = |id: &str, voice: &str, extra: serde_json::Value| {
        let mut layer = json!({"id": id, "voice": voice, "gain": 0.3, "pan": 0.1, "space": 0,
            "tone": 0.4, "mute": false, "notes": [], "automation": []});
        for (key, value) in extra.as_object().unwrap() {
            layer[key] = value.clone();
        }
        layer
    };
    let project = json!({"version": 1, "title": "Band", "bpm": 120, "beats": 4, "seed": 5, "layers": [
        layer("kick", "kick", json!({"notes": kicks, "gain": 0.8})),
        layer("tape", "audio", json!({"group": "bus", "gain": 0.5, "clips": [
            {"source": hash, "converted": hash, "start": 0.3, "to": 0.4, "speed": 0.8, "fade_out": 0.05},
            {"source": hash, "converted": hash, "beat": 2.2, "from": 0.1, "to": 0.5, "speed": 1.25, "reverse": true},
        ]})),
        layer("bass", "round", json!({"notes": [note(0., 3.9, 33)], "duck":
            {"layer": "kick", "also": ["tape"], "drop_db": 14, "attack_ms": 4, "release_ms": 90}})),
        layer("pad", "poly", json!({"group": "bus", "space": 0.3,
            "notes": [note(0., 3., 52), note(0.5, 3., 59)], "duck":
            {"layer": "kick", "drop_db": 9, "attack_ms": 6, "release_ms": 120, "length_ms": 80}})),
        layer("rest", "snare", json!({"group": "bus"})),
        layer("bus", "group", json!({"space": 0.25,
            "automation": [{"beat": 0, "value": 0.2}, {"beat": 3, "value": 0.8}],
            "lanes": [
                {"param": "delay_send", "points": [{"beat": 0, "value": 0.3}]},
                {"param": "delay_ms", "points": [{"beat": 0, "value": 140}]},
                {"param": "low_pass_hz", "points": [{"beat": 0, "value": 900}, {"beat": 3, "value": 6000}]}],
            "duck": {"layer": "kick", "drop_db": 6, "attack_ms": 3, "release_ms": 70}})),
    ]});
    let mut project: Project = serde_json::from_value(project).unwrap();
    let tape = (0..24_000).map(|i| [(i % 200 - 100) as f32 / 400., (i % 150 - 75) as f32 / 300.]);
    let tape = std::sync::Arc::new(tape.collect::<Vec<_>>());
    for clip in &mut project.layers[1].clips {
        clip.samples = tape.clone();
    }
    project.validate().unwrap();
    project
}

/// Whether the score has the echo, room or chorus that a setting belongs to.
fn has_lines(layer: &crate::model::Layer, setting: Setting) -> bool {
    let mine = |l: &crate::control::Lane| Setting::Lane(l.param).effect() == setting.effect();
    layer.lanes.iter().any(mine)
}

/// The numbers of a part, wherever it plays in this voice.
fn numbers(voice: &LayerVoice, id: &str) -> Vec<usize> {
    let parts = voice.parts().enumerate();
    parts.filter(|(_, p)| *p == id).map(|(i, _)| i).collect()
}

fn turn(voice: &mut LayerVoice, id: &str, setting: Setting, value: f32) {
    let numbers = numbers(voice, id);
    assert!(!numbers.is_empty(), "no {id} in here");
    numbers
        .iter()
        .for_each(|&i| voice.set_in(i, setting, value));
}

/// What the mix hears of a layer, played by a voice for it with one setting of
/// one of its parts held from the start.
fn played(
    project: &Project,
    id: &str,
    held: Option<(&str, Setting, f64)>,
    frames: usize,
) -> Vec<[f32; 2]> {
    let mut voice = LayerVoice::prepare(project, id).unwrap();
    if let Some((part, setting, value)) = held {
        turn(&mut voice, part, setting, value as f32);
    }
    let mut out = vec![[0.; 2]; frames];
    voice.process(&mut out);
    out
}

#[test]
fn groups_ducks_and_recordings_in_blocks_are_the_renderers() {
    let project = band();
    for id in ["bus", "bass", "kick"] {
        let expected = layer(&project, id).unwrap();
        for sizes in [vec![1], vec![128], irregular(0x5EED_0011)] {
            same(&expected, &in_blocks(&project, id, &sizes), id);
        }
        // A copy made half way goes on as the original does.
        let mut voice = LayerVoice::prepare(&project, id).unwrap();
        let mut out = vec![[0.; 2]; voice.frames()];
        let (first, second) = out.split_at_mut(50_000);
        voice.process(first);
        voice.clone().process(second);
        same(&expected, &out, id);
    }
    // Alone, a recording is its own; as a part of the group it is refused.
    let mut alone = project.clone();
    alone.layers[1].group = None;
    same(
        &layer(&alone, "tape").unwrap(),
        &played(&alone, "tape", None, layer(&alone, "tape").unwrap().len()),
        "tape",
    );
    let refused = LayerVoice::prepare(&project, "tape").err().unwrap();
    assert!(refused.contains("through the group bus"), "{refused}");
    let bus = LayerVoice::prepare(&project, "bus").unwrap();
    // The kick ducks the pad by its notes and the bus by its sound.
    let parts: Vec<_> = bus.parts().collect();
    assert_eq!(parts, ["bus", "tape", "pad", "kick", "kick"]);
    let bass = LayerVoice::prepare(&project, "bass").unwrap();
    assert!(bass.parts().eq(["bass", "kick", "tape"]));
}

#[test]
fn what_cannot_play_in_blocks_is_refused_inside_too() {
    let mut project = band();
    let processing = json!({"de_ess_db": -30.0});
    project.layers[1].voice_processing = Some(serde_json::from_value(processing).unwrap());
    for id in ["bus", "bass"] {
        let why = LayerVoice::prepare(&project, id).err().unwrap();
        assert!(why.contains("tape has voice processing"), "{why}");
    }
    let mut project = band();
    project.layers[1].clips[0].samples = Default::default();
    for id in ["bus", "bass"] {
        let why = LayerVoice::prepare(&project, id).err().unwrap();
        assert!(
            why.contains("recordings of layer tape are not loaded"),
            "{why}"
        );
    }
}

/// Every setting of every part inside a voice, held from the start, is the
/// score with that value: the group's, its layers', and a trigger's.
#[test]
fn a_part_turned_inside_another_is_the_edited_score() {
    let project = band();
    let still = ["bus", "bass"].map(|id| layer(&project, id).unwrap());
    let turns = |part: usize| {
        let layer = &project.layers[part];
        let fits = move |s: &Setting| {
            s.fits(layer) && !s.is_moved(layer) && (!needs_a_line(*s) || has_lines(layer, *s))
        };
        Setting::all().filter(fits)
    };
    std::thread::scope(|s| {
        for (voice, still, part) in [
            ("bus", &still[0], 0),
            ("bus", &still[0], 1),
            ("bus", &still[0], 3),
            ("bus", &still[0], 5),
            ("bass", &still[1], 0),
            ("bass", &still[1], 2),
        ] {
            let project = &project;
            s.spawn(move || {
                let id = project.layers[part].id.as_str();
                let mut heard = 0;
                for setting in turns(part) {
                    let value = elsewhere(setting);
                    let edited = with_in(project, part, setting, value);
                    edited.validate().unwrap();
                    // That a voice left alone is the renderer's is shown above.
                    let expected = played(&edited, voice, None, 80_000);
                    let got = played(project, voice, Some((id, setting, value)), 80_000);
                    let far = apart(&expected, &got);
                    assert!(far < 3e-5, "{} of {id} in {voice}: {far}", setting.id());
                    heard += usize::from(apart(&expected, &still[..80_000]) > 1e-4);
                }
                assert!(heard >= 4, "{id} in {voice}: {heard} settings are heard");
            });
        }
    });
}

/// Turning what ducks, or how, while it sounds: no step is larger than in the
/// scores it goes between, with some room.
#[test]
fn a_duck_can_be_swept_without_a_click() {
    let step = |x: &[[f32; 2]]| {
        let across = |w: &[[f32; 2]]| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs());
        x.windows(2).map(across).fold(0f32, f32::max)
    };
    let project = band();
    let field = Setting::Field;
    for (voice, part, setting) in [
        ("bass", 2, field(Field::DuckDropDb)),
        ("bass", 2, field(Field::DuckAttackMs)),
        ("bass", 2, field(Field::DuckReleaseMs)),
        ("bass", 0, Setting::Lane(Param::Gain)),
        ("bus", 3, field(Field::DuckDropDb)),
        ("bus", 3, field(Field::DuckAttackMs)),
        ("bus", 3, field(Field::DuckReleaseMs)),
        ("bus", 3, field(Field::DuckLengthMs)),
        ("bus", 5, field(Field::DuckDropDb)),
        ("bus", 5, Setting::Lane(Param::Tone)),
        ("bus", 5, Setting::Lane(Param::DelayFeedback)),
        ("bus", 1, Setting::Lane(Param::Gain)),
    ] {
        let from = setting.read(&project.layers[part]).unwrap();
        let to = elsewhere(setting);
        let mut most = step(&layer(&project, voice).unwrap());
        for share in [0.5, 1.] {
            let there = with_in(&project, part, setting, from + (to - from) * share);
            most = most.max(step(&layer(&there, voice).unwrap()));
        }
        let mut player = LayerVoice::prepare(&project, voice).unwrap();
        let mut out = vec![[0.; 2]; player.frames()];
        for (n, block) in out.chunks_mut(32).enumerate() {
            let up = f64::from(1. - ((n % 300) as f32 / 150. - 1.).abs());
            let id = &project.layers[part].id;
            turn(&mut player, id, setting, (from + (to - from) * up) as f32);
            player.process(block);
        }
        let got = step(&out);
        assert!(
            got < 1.3 * most,
            "{} in {voice}: {got} against {most}",
            setting.id()
        );
    }
}

/// Turned down to nothing in the score, a part is still there for a hand: alone,
/// in a group and as what ducks another.
#[test]
fn a_part_at_no_gain_can_be_turned_up() {
    let gain = Setting::Lane(Param::Gain);
    let project = band();
    for (part, voices) in [
        (0, &["kick", "bass", "bus"][..]),
        (1, &["bus", "bass"]),
        (3, &["bus"]),
    ] {
        let down = with_in(&project, part, gain, 0.);
        let id = project.layers[part].id.as_str();
        for voice in voices {
            assert!(played(&down, voice, None, 80_000) == layer(&down, voice).unwrap()[..80_000]);
            let up = with_in(&project, part, gain, 0.6);
            let far = apart(
                &played(&up, voice, None, 80_000),
                &played(&down, voice, Some((id, gain, 0.6)), 80_000),
            );
            assert!(far < 3e-5, "{id} in {voice}: {far}");
        }
    }
}

/// A group without effects ends as its recordings do; given one, it fades.
#[test]
fn a_dry_group_given_an_effect_ends_like_the_edited_score() {
    let mut project = band();
    let bus = &mut project.layers[5];
    (bus.space, bus.duck) = (0., None);
    bus.lanes.clear();
    // Something that sounds to the very end.
    project.layers[3].lanes = serde_json::from_value(json!([
        {"param": "delay_send", "points": [{"beat": 0, "value": 1}]},
        {"param": "delay_feedback", "points": [{"beat": 0, "value": 0.85}]},
    ]))
    .unwrap();
    let frames = layer(&project, "bus").unwrap().len();
    for (setting, value) in [
        (Setting::Field(Field::Space), 0.4),
        (Setting::Lane(Param::EqDb), 9.),
        (Setting::Lane(Param::Pan), -0.7),
    ] {
        let edited = layer(&with_in(&project, 5, setting, value), "bus").unwrap();
        let got = played(&project, "bus", Some(("bus", setting, value)), frames);
        let far = apart(&edited, &got);
        assert!(far < 3e-5, "{}: {far}", setting.id());
        assert!(
            edited[frames - 6000..]
                .iter()
                .flatten()
                .any(|x| x.abs() > 1e-4)
        );
    }
}

/// A recording that an echo or a room rings on in fades at the end of the print,
/// as an instrument does. Without effects it keeps every sample to the end.
#[test]
fn a_recording_given_an_effect_ends_like_the_edited_score() {
    let mut project = band();
    project.layers[1].group = None;
    let frames = layer(&project, "tape").unwrap().len();
    for (setting, value) in [
        (Setting::Field(Field::Space), 1.),
        (Setting::Lane(Param::EqDb), 9.),
    ] {
        let edited = layer(&with_in(&project, 1, setting, value), "tape").unwrap();
        let got = played(&project, "tape", Some(("tape", setting, value)), frames);
        let far = apart(&edited, &got);
        assert!(far < 3e-5, "{}: {far}", setting.id());
        assert_eq!(edited[frames - 1], [0.; 2]);
    }
    let mut wet = project.clone();
    wet.layers[1].lanes = serde_json::from_value(json!([
        {"param": "room_send", "points": [{"beat": 0, "value": 1}]},
        {"param": "room_decay", "points": [{"beat": 0, "value": 8}]},
    ]))
    .unwrap();
    wet.validate().unwrap();
    let out = layer(&wet, "tape").unwrap();
    let peak = |part: &[[f32; 2]]| part.iter().flatten().fold(0f32, |m, x| m.max(x.abs()));
    assert!(peak(&out[frames - 14_000..frames - 12_000]) > 1e-4);
    assert!(peak(&out[frames - 100..]) < 1e-4);
    assert_eq!(out[frames - 1], [0.; 2]);
    same(&out, &in_blocks(&wet, "tape", &[128]), "tape with a room");
}

/// Nothing but dry recordings: the print has no tail, and the tape plays to its
/// last frame. An effect turned up by hand must not fade the tape itself. The
/// edited score has a tail, so it is compared up to where the score ends.
#[test]
fn a_print_without_a_tail_is_not_faded_by_an_effect() {
    let mut project = band();
    let (mut tape, mut bus) = (project.layers[1].clone(), project.layers[5].clone());
    let samples: Vec<_> = (0..96_000)
        .map(|i| [(i % 200 - 100) as f32 / 400.; 2])
        .collect();
    tape.clips.truncate(1);
    let clip = &mut tape.clips[0];
    (clip.start, clip.to, clip.speed, clip.fade_out) = (Some(0.), 2., 1., 0.);
    clip.samples = samples.into();
    (bus.space, bus.duck) = (0., None);
    bus.lanes.clear();
    project.layers = vec![tape, bus];
    project.validate().unwrap();
    for (index, id) in [(0, "tape"), (1, "bus")] {
        if id == "tape" {
            project.layers[0].group = None;
        } else {
            project.layers[0].group = Some("bus".into());
        }
        let frames = layer(&project, id).unwrap().len();
        assert_eq!(frames, 96_000);
        for (setting, value) in [
            (Setting::Field(Field::Space), 0.3),
            (Setting::Lane(Param::EqDb), 6.),
        ] {
            let edited = layer(&with_in(&project, index, setting, value), id).unwrap();
            assert!(edited.len() > frames);
            let got = played(&project, id, Some((id, setting, value)), frames);
            let far = apart(&edited[..frames], &got);
            assert!(far < 3e-5, "{id} {}: {far}", setting.id());
        }
    }
}

/// Muted from the start it is the score that mutes it: a kick that is muted ducks
/// nothing, by its sound or by its notes.
#[test]
fn a_muted_part_is_the_score_that_mutes_it() {
    let project = band();
    for (part, voices) in [
        (0, &["bass", "bus"][..]),
        (1, &["bus", "bass"]),
        (3, &["bus"]),
    ] {
        let mut muted = project.clone();
        muted.layers[part].mute = true;
        let id = project.layers[part].id.as_str();
        for voice in voices {
            let expected = layer(&muted, voice).unwrap();
            let mut player = LayerVoice::prepare(&project, voice).unwrap();
            let numbers = numbers(&player, id);
            numbers.iter().for_each(|&i| player.mute_in(i, true));
            let mut out = vec![[0.; 2]; expected.len()];
            player.process(&mut out);
            assert!(expected == out, "{id} muted in {voice}");
            assert!(expected != layer(&project, voice).unwrap());
        }
    }
}

/// Muted and heard again while it sounds, it goes and comes over 10 ms, and is
/// then what it would have been.
#[test]
fn a_part_is_muted_and_heard_again_without_a_click() {
    let project = band();
    let whole = layer(&project, "bass").unwrap();
    let mut player = LayerVoice::prepare(&project, "bass").unwrap();
    let mut out = vec![[0.; 2]; 60_000];
    let (first, rest) = out.split_at_mut(20_000);
    let (gone, back) = rest.split_at_mut(10_000);
    player.process(first);
    player.mute_in(0, true);
    player.process(gone);
    player.mute_in(0, false);
    player.process(back);
    assert!(out[20_480..30_000].iter().flatten().all(|x| *x == 0.));
    assert!(out[30_480..] == whole[30_480..60_000]);
    let others = [whole[..60_000].to_vec()];
    assert!(sharper(&out, &others) < 1.3);
    // A number that is not there is nothing to turn.
    player.mute_in(99, true);
    player.set_in(99, Setting::Lane(Param::Gain), 1.);
}

/// In a group the kick is there as itself and as what ducks: with only the heard
/// one muted, the rest of the group goes on being ducked.
#[test]
fn a_part_that_is_heard_can_be_told_from_a_trigger() {
    let mut project = band();
    let kick = project.layers.iter_mut().find(|l| l.id == "kick").unwrap();
    kick.group = Some("bus".into());
    // It ducks the pad inside and nothing else.
    let bus = project.layers.iter_mut().find(|l| l.id == "bus").unwrap();
    bus.duck = None;
    project.validate().unwrap();
    let whole = LayerVoice::prepare(&project, "bus").unwrap();
    let kicks = numbers(&whole, "kick");
    let heard: Vec<_> = kicks.iter().filter(|&&i| whole.is_heard(i)).collect();
    assert_eq!((kicks.len(), heard.len()), (2, 1));
    assert!(whole.is_heard(0) && !whole.is_heard(99));
    assert!(numbers(&whole, "pad").iter().all(|&i| whole.is_heard(i)));

    let played = |mute: &[usize]| {
        let mut voice = whole.clone();
        mute.iter().for_each(|&i| voice.mute_in(i, true));
        let mut out = vec![[0.; 2]; 48_000];
        voice.process(&mut out);
        out
    };
    // With both muted it is the score that mutes it, and nothing is ducked.
    let sound = |x: &Project| layer(x, "bus").unwrap()[..48_000].to_vec();
    let mut gone = project.clone();
    gone.layers
        .iter_mut()
        .find(|l| l.id == "kick")
        .unwrap()
        .mute = true;
    let (silent, still_ducked) = (sound(&gone), played(&[*heard[0]]));
    assert!(silent == played(&kicks));
    assert!(apart(&silent, &still_ducked) > 1e-3);
    let mut free = project.clone();
    free.layers.iter_mut().find(|l| l.id == "pad").unwrap().duck = None;
    free.layers
        .iter_mut()
        .find(|l| l.id == "kick")
        .unwrap()
        .mute = true;
    assert!(sound(&free) == silent);
}

/// A trigger that the score mutes, or that has nothing to play, has no number,
/// whether the duck goes by notes or by sound; the others trigger as before.
#[test]
fn a_trigger_the_score_mutes_has_no_number() {
    for length in [None, Some(80)] {
        let mut json = serde_json::to_value(band()).unwrap();
        json["layers"]
            .as_array_mut()
            .unwrap()
            .retain(|l| l["voice"] != "audio");
        let mut project: Project = serde_json::from_value(json).unwrap();
        let mut snare = project.layers[0].clone();
        (snare.id, snare.voice) = ("clap".into(), "snare".into());
        snare.notes.truncate(2);
        project.layers.push(snare);
        project.layers[0].mute = true;
        let bass = project.layers.iter_mut().find(|l| l.id == "bass").unwrap();
        let mut duck = json!({"layer": "kick", "also": ["clap", "rest"], "drop_db": 14,
            "attack_ms": 4, "release_ms": 90});
        if let Some(ms) = length {
            duck["length_ms"] = ms.into();
        }
        bass.duck = Some(serde_json::from_value(duck).unwrap());
        project.validate().unwrap();
        let mut voice = LayerVoice::prepare(&project, "bass").unwrap();
        assert!(voice.parts().eq(["bass", "clap"]));
        let expected = layer(&project, "bass").unwrap();
        let mut out = vec![[0.; 2]; expected.len()];
        voice.process(&mut out);
        assert!(expected == out);
    }
}
