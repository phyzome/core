//! SMF export and constant-tempo import. Sound settings are optional metadata, never a second
//! source for notes or CC1: edits to the MIDI events always win. Native lanes
//! and gestures retain their fractional beats. Motif snapshots are inert
//! templates; locks constrain future edits, never the imported event stream.
use crate::model::{Layer, Note, PPQ, Point, Project, tick, tick_at};
use midly::{
    Format, Header, MetaMessage as Meta, MidiMessage as Msg, Smf, Timing, TrackEvent,
    TrackEventKind::{self as Kind, Meta as Info, Midi},
};

const PATCH: &[u8] = b"\x7dPHYZOME/1:";
/// Every note of a full score twice, and its CC1 points.
const MAX_EVENTS: usize = 65536;
/// As much as a project file may hold, so every score can be exported.
const PATCH_LIMIT: usize = crate::store::PROJECT_LIMIT;
/// The patch, and room for the notes.
pub(crate) const MAX_BYTES: usize = PATCH_LIMIT + (2 << 20);
const DEFAULT_TEMPO: u32 = 500_000;

fn micros(bpm: f64) -> u32 {
    (60_000_000. / bpm).round() as u32
}

pub fn encode(project: &Project) -> Result<Vec<u8>, String> {
    project.validate()?;
    let mut patch = project.clone();
    // Older versions read the patch too, and refuse a field they do not know.
    patch.saved_by = None;
    for layer in &mut patch.layers {
        layer.notes.clear();
        layer.automation.clear();
    }
    let mut data = PATCH.to_vec();
    serde_json::to_writer(&mut data, &patch).map_err(|e| e.to_string())?;
    if data.len() > PATCH_LIMIT {
        return Err("native MIDI patch exceeds 4 MiB".into());
    }
    let mut smf = Smf::new(Header::new(Format::Parallel, Timing::Metrical(PPQ.into())));
    let end = tick(project.beats);
    let info = |delta: u32, meta| TrackEvent {
        delta: delta.into(),
        kind: Info(meta),
    };
    let mut conductor = vec![
        info(0, Meta::TrackName(project.title.as_bytes())),
        info(0, Meta::Tempo(micros(project.bpm).into())),
        info(0, Meta::TimeSignature(4, 2, 24, 8)),
        info(0, Meta::SequencerSpecific(&data)),
    ];
    let mut last = 0;
    let clock = project.clock();
    if clock.variable() {
        // MIDI has steps only. Sample ramps every 10 ticks (at most 86,400
        // intervals) plus marker ticks. Carry rounding error across intervals.
        let mut stops: Vec<_> = (10..end).step_by(10).collect();
        stops.extend(project.tempo_map.iter().map(|p| tick(p.beat)));
        stops.push(end);
        stops.sort_unstable();
        stops.dedup();
        let mut elapsed = 0.;
        let mut previous = 0;
        let mut start = 0;
        for stop in stops.into_iter().filter(|&s| s > 0) {
            let ppq = f64::from(PPQ);
            let goal = clock.frames(f64::from(stop) / ppq) * (1e6 / 48000.) * ppq;
            let ticks = f64::from(stop - start);
            let tempo = ((goal - elapsed) / ticks).round() as u32;
            elapsed += ticks * f64::from(tempo);
            if start == 0 {
                conductor[1] = info(0, Meta::Tempo(tempo.into()));
            } else if tempo != previous {
                conductor.push(info(start - last, Meta::Tempo(tempo.into())));
                last = start;
            }
            previous = tempo;
            start = stop;
        }
    }
    conductor.push(info(end - last, Meta::EndOfTrack));
    smf.tracks.push(conductor);
    for (i, layer) in project.layers.iter().enumerate() {
        let mut track = vec![info(0, Meta::TrackName(layer.id.as_bytes()))];
        // Sixteen channels to a port. The first port goes unsaid, so a score of
        // up to 16 layers exports the bytes it always did.
        if i >= 16 {
            track.push(info(0, Meta::MidiPort(((i / 16) as u8).into())));
        }
        let mut events = Vec::new();
        for n in &layer.notes {
            let key = n.key.into();
            events.push((
                tick(n.beat),
                2,
                Msg::NoteOn {
                    key,
                    vel: n.vel.into(),
                },
            ));
            events.push((tick(n.beat + n.len), 0, Msg::NoteOff { key, vel: 0.into() }));
        }
        for p in &layer.automation {
            events.push((
                tick(p.beat),
                1,
                Msg::Controller {
                    controller: 1.into(),
                    value: ((p.value * 127.).round() as u8).into(),
                },
            ));
        }
        // Release before retrigger at the same tick; stable for simultaneous chords.
        events.sort_by_key(|&(at, order, _)| (at, order));
        let mut last = 0;
        for (at, _, message) in events {
            track.push(TrackEvent {
                delta: (at - last).into(),
                kind: Midi {
                    channel: ((i % 16) as u8).into(),
                    message,
                },
            });
            last = at;
        }
        track.push(info(end - last, Meta::EndOfTrack));
        smf.tracks.push(track);
    }
    let mut bytes = Vec::new();
    smf.write_std(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

pub fn decode(bytes: &[u8]) -> Result<Project, String> {
    if bytes.len() > MAX_BYTES || !bytes.starts_with(b"MThd\0\0\0\x06") {
        return Err("expected standard MIDI header, at most 6 MiB".into());
    }
    let (header, tracks) = midly::parse(bytes).map_err(|e| e.to_string())?;
    let Timing::Metrical(ppq) = header.timing else {
        return Err("SMPTE timing unsupported".into());
    };
    let ppq = ppq.as_int();
    if ppq == 0 || header.format == Format::Sequential {
        return Err("expected SMF type 0/1 with positive PPQ".into());
    }
    let expected = tracks.size_hint().0;
    if !(1..=64).contains(&expected) || (header.format == Format::SingleTrack && expected != 1) {
        return Err("invalid track count or more than 64 tracks".into());
    }
    let mut count = 0;
    let mut end = 0;
    let mut tempo = None;
    let mut tempo_at_start = false;
    let mut patch = None;
    let mut messages = Vec::new();
    let mut events = 0;
    for track in tracks {
        count += 1;
        let mut at = 0u32;
        let mut ended = false;
        let mut port = 0;
        for event in track.map_err(|e| e.to_string())?.bytemapped() {
            events += 1;
            if ended || events > MAX_EVENTS {
                return Err("events after track end or more than 65536 events".into());
            }
            let (raw, event) = event.map_err(|e| e.to_string())?;
            // midly accepts extra bytes on fixed-size metadata even in strict
            // mode. Don't silently discard a malformed tempo, meter or ending.
            match event.kind {
                Info(Meta::EndOfTrack) if raw.len() != 3 => {
                    return Err("bad end-of-track length".into());
                }
                Info(Meta::Tempo(_)) if raw.len() != 6 => return Err("bad tempo length".into()),
                Info(Meta::TimeSignature(..)) if raw.len() != 7 => {
                    return Err("bad meter length".into());
                }
                Info(Meta::MidiPort(_)) if raw.len() != 4 => return Err("bad port length".into()),
                _ => {}
            }
            at = at
                .checked_add(event.delta.as_int())
                .ok_or("MIDI tick overflow")?;
            match event.kind {
                Midi { channel, message } => {
                    messages.push((at, port * 16 + usize::from(channel.as_int()), message));
                }
                Info(Meta::MidiPort(p)) => port = usize::from(p.as_int()),
                Info(Meta::EndOfTrack) => ended = true,
                Info(Meta::Tempo(us)) => {
                    let us = us.as_int();
                    if us == 0 || tempo.is_some_and(|prev| prev != us) {
                        return Err("expected constant nonzero tempo set at beat zero".into());
                    }
                    tempo = Some(us);
                    tempo_at_start |= at == 0;
                }
                Info(Meta::SequencerSpecific(data)) if data.starts_with(PATCH) => {
                    if at != 0 || patch.is_some() || data.len() > PATCH_LIMIT {
                        return Err("invalid PHYZOME metadata".into());
                    }
                    let p = serde_json::from_slice::<crate::model::Object<Project>>(
                        &data[PATCH.len()..],
                    )
                    .map_err(|e| e.to_string())?
                    .0;
                    p.validate()?;
                    if p.layers
                        .iter()
                        .any(|l| !l.notes.is_empty() || !l.automation.is_empty())
                    {
                        return Err("unexpected events in patch metadata".into());
                    }
                    patch = Some(p);
                }
                Info(
                    Meta::TimeSignature(4, 2, _, 8)
                    | Meta::TrackName(_)
                    | Meta::TrackNumber(_)
                    | Meta::Text(_)
                    | Meta::Copyright(_)
                    | Meta::InstrumentName(_)
                    | Meta::Lyric(_)
                    | Meta::Marker(_)
                    | Meta::CuePoint(_)
                    | Meta::ProgramName(_)
                    | Meta::KeySignature(_, _)
                    | Meta::MidiChannel(_),
                ) => {}
                Info(_) => {
                    return Err("unsupported MIDI metadata (expected 4/4)".into());
                }
                Kind::SysEx(_) | Kind::Escape(_) => {
                    return Err("system messages unsupported".into());
                }
            }
        }
        if !ended {
            return Err("missing end-of-track".into());
        }
        end = end.max(at);
    }
    if count != expected {
        return Err("track count mismatch".into());
    }
    let beats = |t: u32| f64::from(t) / f64::from(ppq);
    let us = tempo.unwrap_or(DEFAULT_TEMPO);
    if us != DEFAULT_TEMPO && !tempo_at_start {
        return Err("tempo changes unsupported".into());
    }
    let mut project = patch.unwrap_or_else(|| Project {
        version: 1,
        saved_by: None,
        title: "MIDI import".into(),
        bpm: 120.,
        tempo_map: vec![],
        video: None,
        beats: 0.,
        seed: 1,
        layers: vec![],
        memory: None,
    });
    if project.clock().variable() {
        return Err("tempo changes unsupported on MIDI import".into());
    }
    if micros(project.bpm) != us {
        project.tempo_map.clear();
        project.bpm = 60_000_000. / f64::from(us);
    }
    if tick_at(project.beats, ppq) != end {
        // A previously inert terminal step could now be active or past
        // the end. The MIDI timeline wins over the old patch.
        project.tempo_map.clear();
        project.beats = beats(end);
    }
    messages.sort_by_key(|m| m.0);
    let channels: std::collections::BTreeSet<_> = messages.iter().map(|m| m.1).collect();
    for ch in channels {
        let stream = messages.iter().filter(|m| m.1 == ch);
        let layer = if let Some(l) = project.layers.get_mut(ch) {
            l
        } else {
            project.layers.push(Layer {
                clips: vec![],
                duck: None,
                group: None,
                off: vec![],
                voice_processing: None,
                resonators: None,
                resonator_key: None,
                continuous: None,
                id: format!("ch{}", ch + 1),
                voice: "pluck".into(),
                gain: 0.5,
                pan: 0.,
                width: 1.,
                bass_mono_hz: 0.,
                drum: None,
                tone: 0.5,
                space: 0.2,
                mute: false,
                synth: None,
                performance: None,
                lanes: vec![],
                gestures: vec![],
                notes: vec![],
                automation: vec![],
            });
            project.layers.last_mut().unwrap()
        };
        let mut active = [None; 128];
        for &(at, _, message) in stream {
            match message {
                Msg::NoteOn { key, vel } if vel.as_int() > 0 => {
                    let slot = &mut active[usize::from(key.as_int())];
                    if slot.replace((at, layer.notes.len())).is_some() {
                        return Err("ambiguous overlapping MIDI notes on same channel/key".into());
                    }
                    layer.notes.push(Note {
                        beat: beats(at),
                        len: 0.,
                        key: key.as_int(),
                        vel: vel.as_int(),
                    });
                }
                Msg::NoteOff { key, .. } | Msg::NoteOn { key, .. } => {
                    let (start, i) = active[usize::from(key.as_int())]
                        .take()
                        .ok_or("unmatched note off")?;
                    layer.notes[i].len = if beats(at) > project.beats {
                        project.beats - beats(start)
                    } else {
                        beats(at - start)
                    };
                }
                Msg::Controller { controller, value } if controller.as_int() == 1 => {
                    layer.automation.push(Point {
                        beat: beats(at).min(project.beats),
                        value: f64::from(value.as_int()) / 127.,
                    });
                }
                _ => return Err("unsupported MIDI message: only notes and CC1 accepted".into()),
            }
        }
        if active.iter().any(Option::is_some) {
            return Err("unterminated MIDI note".into());
        }
    }
    project.validate()?;
    Ok(project)
}
