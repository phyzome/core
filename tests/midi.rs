mod common;

use midly::{Format, Smf, Timing, TrackEventKind::Midi};
use phyzome::{
    midi,
    model::{Note, Project},
};
use serde_json::json;
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str]) {
    let output = common::phyzome(dir)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn rendered_midi_preserves_resonator_bank_and_audio() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let score = json!({
        "title":"Bell", "beats":2, "bpm":120,
        "layers":[{"id":"bell","voice":"rim","gain":0.2,"space":0}]
    });
    let bank = json!([
        {"frequency_hz":550.5,"amplitude":0.25,"decay_ms":300.0},
        {"frequency_hz":220.0,"amplitude":0.5,"decay_ms":600.0}
    ]);
    let edits = json!([
        {"op":"resonators","layer":"bell","modes":bank},
        {"op":"insert","layer":"bell","note":{"beat":0,"len":1,"key":48,"vel":90}}
    ]);
    cli(dir, &["new", "source.json", &score.to_string()]);
    cli(dir, &["edit", "source.json", &edits.to_string()]);
    cli(dir, &["render", "source.json", "before"]);
    cli(dir, &["import", "before/song.mid", "restored.json"]);
    let restored: Project =
        serde_json::from_slice(&fs::read(dir.join("restored.json")).unwrap()).unwrap();
    assert_eq!(json!(restored.layers[0].resonators), bank);

    cli(dir, &["render", "restored.json", "after"]);
    for file in ["mix.wav", "stems/bell.wav"] {
        let before = fs::read(dir.join("before").join(file)).unwrap();
        let after = fs::read(dir.join("after").join(file)).unwrap();
        assert!(before[44..].iter().any(|&b| b != 0), "silent {file}");
        assert!(before == after, "{file} changed after MIDI import");
    }
}

#[test]
fn a_score_round_trips_without_duplicating_events_in_metadata() {
    let original = common::project("ensemble");
    let data = midi::encode(&original).unwrap();
    let parsed = Smf::parse(&data).unwrap();
    assert_eq!(parsed.header.format, Format::Parallel);
    assert_eq!(parsed.header.timing, Timing::Metrical(480.into()));
    assert_eq!(parsed.tracks.len(), original.layers.len() + 1);
    for (i, track) in parsed.tracks[1..].iter().enumerate() {
        let layer = &original.layers[i];
        let mut count = 0;
        for event in track {
            if let Midi { channel, .. } = event.kind {
                assert_eq!(channel.as_int() as usize, i);
                count += 1;
            }
        }
        assert_eq!(count, layer.notes.len() * 2 + layer.automation.len());
    }
    assert_eq!(midi::decode(&data).unwrap(), original);
    let mut edited = parsed;
    edited.tracks[1].retain(|event| !matches!(event.kind, Midi { .. }));
    let mut bytes = vec![];
    edited.write_std(&mut bytes).unwrap();
    let decoded = midi::decode(&bytes).unwrap();
    assert!(decoded.layers[0].notes.is_empty());
    assert!(decoded.layers[0].automation.is_empty());
}

#[test]
fn midi_patch_rejects_explicit_null_synth() {
    let project = common::project("analog");
    let mut bytes = midi::encode(&project).unwrap();
    let synth = serde_json::to_vec(&project.layers[0].synth).unwrap();
    // Keep the SMF event and track lengths intact.
    let start = bytes.windows(synth.len()).position(|w| w == synth).unwrap();
    bytes[start..start + synth.len()].fill(b' ');
    bytes[start..start + 4].copy_from_slice(b"null");
    Smf::parse(&bytes).unwrap();
    assert!(midi::decode(&bytes).is_err());
}

// Independent SMF type 0 fixture at 96 PPQ, not produced by the encoder.
fn smf(track: &[u8]) -> Vec<u8> {
    let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk".to_vec();
    bytes.extend((track.len() as u32).to_be_bytes());
    bytes.extend(track);
    bytes
}

#[test]
fn foreign_midi_import_uses_pluck_without_resonators_even_on_channel_ten() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = smf(&[0, 0x99, 36, 90, 96, 0x89, 36, 0, 0, 0xff, 0x2f, 0]);
    fs::write(dir.join("foreign.mid"), input).unwrap();
    cli(dir, &["import", "foreign.mid", "imported.json"]);
    let imported: Project =
        serde_json::from_slice(&fs::read(dir.join("imported.json")).unwrap()).unwrap();
    assert_eq!(imported.layers.len(), 1);
    let layer = &imported.layers[0];
    assert_eq!(layer.id, "ch10");
    assert_eq!(layer.voice, "pluck");
    assert!(layer.resonators.is_none());
    assert_eq!(layer.notes[0].key, 36);
}

#[test]
fn adjacent_960_ppq_notes_share_one_rounded_endpoint() {
    let mut input = smf(&[
        125, 0x90, 60, 90, 120, 0x80, 60, 0, // ticks 125..245
        0, 0x90, 60, 80, 120, 0x80, 60, 0, // 245..365
        0, 0xff, 0x2f, 0,
    ]);
    input[12..14].copy_from_slice(&960u16.to_be_bytes());
    let mut project = midi::decode(&input).unwrap();
    let endpoints = |p: &Project| {
        let bytes = midi::encode(p).unwrap();
        let smf = Smf::parse(&bytes).unwrap();
        let mut tick = 0;
        smf.tracks[1]
            .iter()
            .filter_map(|e| {
                tick += e.delta.as_int();
                matches!(e.kind, Midi { .. }).then_some(tick)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(endpoints(&project), [63, 123, 123, 183]);
    let reloaded = midi::decode(&midi::encode(&project).unwrap()).unwrap();
    assert_eq!(endpoints(&reloaded), [63, 123, 123, 183]);

    // Real offsets on either side of a tie must not be snapped to it.
    project.layers[0].notes[0].len -= 1e-10;
    assert_eq!(endpoints(&project), [63, 122, 123, 183]);
    project.layers[0].notes[0].len += 2e-10;
    project.layers[0].notes[1].beat -= 1e-10;
    assert!(project.validate().unwrap_err().contains("overlapping"));
}

#[test]
fn gate_budget_applies_before_and_after_midi_quantization() {
    let mut project = common::project("ensemble");
    project.layers.truncate(1);
    project.bpm = 120.;
    project.beats = 720.;
    project.layers[0].notes = (0..32)
        .map(|key| Note {
            beat: 0.,
            key,
            vel: 80,
            len: if key < 24 { 674.999 } else { 675.0029 },
        })
        .collect();
    // Below 21600 beats in JSON, eight ticks over the limit on export.
    assert!(
        midi::encode(&project)
            .unwrap_err()
            .contains("after MIDI quantization")
    );
    for n in &mut project.layers[0].notes {
        n.len = 675.;
    }
    assert_eq!(
        midi::decode(&midi::encode(&project).unwrap()).unwrap(),
        project
    );
    project.layers[0].notes[0].len += 0.0001;
    assert!(project.validate().is_err()); // source over, even though MIDI fits
}

#[test]
fn multiple_channels_running_status_zero_velocity_and_retrigger() {
    let input = smf(&[
        0, 0xff, 0x51, 3, 9, 0x27, 0xc0, // 600000 us
        0, 0xb4, 1, 90, 0, 0x94, 60, 100, 0, 0x90, 60, 45, 96, 60, 0, 0, 60, 80, 48, 0x84, 60, 0,
        48, 0x80, 60, 1, 96, 0xff, 0x2f, 0,
    ]);
    let project = midi::decode(&input).unwrap();
    assert_eq!(project.bpm, 100.);
    assert_eq!(project.beats, 3.);
    assert_eq!(project.layers.len(), 2);
    assert_eq!(project.layers[0].id, "ch1");
    assert_eq!(project.layers[0].notes[1].beat, 1.);
    assert_eq!(project.layers[0].notes[1].vel, 80);
    let layer = &project.layers[1];
    assert_eq!(layer.id, "ch5");
    assert_eq!(layer.notes[0].len, 1.5);
    assert_eq!(layer.automation[0].value, 90. / 127.);
    assert_eq!(
        midi::decode(&midi::encode(&project).unwrap()).unwrap(),
        project
    );
}

#[test]
fn rejects_ambiguous_truncated_or_unsupported_music() {
    for unsupported in [
        &[0, 0x90, 60, 90][..],              // overlap
        &[0, 0x80, 61, 0],                   // unrelated note off
        &[0, 0xb0, 64, 127],                 // sustain
        &[0, 0xc0, 4],                       // program change
        &[0, 0xe0, 0, 70],                   // pitch bend
        &[0, 0xff, 0x58, 4, 3, 2, 24, 8],    // 3/4
        &[48, 0xff, 0x51, 3, 9, 0x27, 0xc0], // tempo change
        &[0, 0xf0, 1, 0xf7],                 // SysEx
        &[0, 0xff, 0x2f, 0],                 // premature end
    ] {
        let track = [
            &[0, 0x90, 60, 70],
            unsupported,
            &[96, 0x80, 60, 0, 0, 0xff, 0x2f, 0],
        ]
        .concat();
        assert!(midi::decode(&smf(&track)).is_err(), "{unsupported:?}");
    }
    assert!(midi::decode(&smf(&[0, 0x90, 60, 70, 96, 0xff, 0x2f, 0])).is_err());
    let data = smf(&[0, 0x90, 60, 70, 96, 0x80, 60, 0, 0, 0xff, 0x2f, 0]);
    assert!(
        midi::decode(&smf(&[
            0, 0x90, 60, 70, 96, 0x80, 60, 0, 0, 0xff, 0x2f, 1, 42
        ]))
        .is_err()
    );
    for len in 0..data.len() {
        assert!(midi::decode(&data[..len]).is_err());
    }
    for (index, value) in [(9, 2), (11, 2), (12, 0xe7), (13, 0)] {
        let mut altered = data.clone();
        altered[index] = value;
        assert!(midi::decode(&altered).is_err());
    }
}

#[test]
fn validates_model_before_export() {
    let mut project = common::project("ensemble");
    let original = project.clone();
    for break_it in [
        |p: &mut Project| p.layers[1].id = p.layers[0].id.clone(),
        |p: &mut Project| p.layers[0].id = "../out".into(),
        |p: &mut Project| p.layers[0].voice = "other".into(),
        |p: &mut Project| p.layers[0].gain = f64::NAN,
        |p: &mut Project| p.bpm = f64::INFINITY,
        |p: &mut Project| p.beats = 1e10,
        |p: &mut Project| p.layers[0].notes[0].len = 0.,
        |p: &mut Project| p.layers[0].notes[0].vel = 0,
        |p: &mut Project| p.layers[0].notes[0].beat = -1.,
        |p: &mut Project| p.layers[0].automation.reverse(),
        |p: &mut Project| p.layers[0].notes = vec![p.layers[0].notes[0]; 8193],
        |p: &mut Project| p.layers = vec![p.layers[0].clone(); 17],
    ] {
        break_it(&mut project);
        assert!(midi::encode(&project).is_err());
        project = original.clone();
    }
}

#[test]
fn layers_past_sixteen_keep_their_own_notes() {
    let mut project = common::project("ensemble");
    project.layers.truncate(1);
    let first = project.layers[0].clone();
    for i in 1..32 {
        let mut layer = first.clone();
        layer.id = format!("part{i}");
        for note in &mut layer.notes {
            note.key = 30 + i;
        }
        project.layers.push(layer);
    }
    let bytes = midi::encode(&project).unwrap();
    assert_eq!(midi::decode(&bytes).unwrap(), project);
    let parsed = Smf::parse(&bytes).unwrap();
    let port = |track: usize| {
        parsed.tracks[track].iter().find_map(|e| match e.kind {
            midly::TrackEventKind::Meta(midly::MetaMessage::MidiPort(p)) => Some(p.as_int()),
            _ => None,
        })
    };
    assert_eq!(
        (port(1), port(16), port(17), port(32)),
        (None, None, Some(1), Some(1))
    );
}

#[test]
fn a_score_with_every_clip_it_may_hold_is_saved_and_exported() {
    let clip = |i: usize| {
        json!({"source":"a".repeat(64),"converted":"b".repeat(64),"beat":i as f64 / 7.,
            "from":0.123456789,"to":0.223456789,"speed":1.123456789,"gain":0.987654321,
            "fade_in":0.012345678,"fade_out":0.012345678,"reverse":true})
    };
    let mut layers: Vec<_> = (0..2)
        .map(|l| {
            json!({"id":format!("tape{l}"),"voice":"audio","gain":0.3,"pan":0,"space":0,"tone":0.5,
                "mute":false,"notes":[],"automation":[],
                "clips":(0..2048).map(clip).collect::<Vec<_>>()})
        })
        .collect();
    let notes: Vec<_> = (0..8192)
        .map(|i| json!({"beat":i as f64 / 24. + 0.123456789,"len":0.0123456789,"key":60,"vel":100}))
        .collect();
    layers.push(
        json!({"id":"keys","voice":"round","gain":0.3,"pan":0,"space":0,"tone":0.5,
        "mute":false,"notes":notes,"automation":[]}),
    );
    let score = json!({"version":1,"title":"Full","bpm":120,"beats":400,"seed":1,"layers":layers});
    let project: Project = serde_json::from_value(score).unwrap();
    let bytes = midi::encode(&project).unwrap();
    assert_eq!(midi::decode(&bytes).unwrap().layers[0], project.layers[0]);
    // Projects are saved indented, and hold at most 4 MiB.
    let saved = serde_json::to_vec_pretty(&project).unwrap();
    assert!(saved.len() < 7 << 19, "{}", saved.len());
}

#[test]
fn a_score_with_every_note_and_lane_point_is_saved_and_exported() {
    let layers: Vec<_> = (0..16)
        .map(|l| {
            let notes: Vec<_> = (0..1024)
                .map(|i| json!({"beat":(i * 16 + l) as f64 / 16.384 * 0.7,"len":0.123456789,"key":60,"vel":100}))
                .collect();
            let points: Vec<_> = (0..1024)
                .map(|i| json!({"beat":i as f64 / 1.4567,"value":(i % 97) as f64 / 97.}))
                .collect();
            json!({"id":format!("part{l}"),"voice":"poly","gain":0.1,"pan":0,"space":0,"tone":0.5,
                "synth":{"lfo_hz":1,"lfo_depth":0,"lfo_target":"filter","lfo_wave":"sine",
                    "detune_cents":0,"drive":0,"attack_ms":5,"release_ms":100},
                "mute":false,"notes":notes,"automation":[],
                "lanes":[{"param":"gain","points":points}]})
        })
        .collect();
    let score = json!({"version":1,"title":"Full","bpm":120,"beats":720,"seed":1,"layers":layers});
    let project: Project = serde_json::from_value(score).unwrap();
    project.validate().unwrap();
    let bytes = midi::encode(&project).unwrap();
    assert_eq!(midi::decode(&bytes).unwrap().layers.len(), 16);
    let saved = serde_json::to_vec_pretty(&project).unwrap();
    assert!(saved.len() < 4 << 20, "{}", saved.len());
}
