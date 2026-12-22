//! Read-only score evidence in fixed four-second windows. The optional PCM
//! evidence is separate: gates alone cannot establish level or silence.
use crate::{
    memory::before,
    model::{Layer, Note, Project, tick},
    store,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

mod bands;
mod returns;
mod suggest;
mod wav;
pub(crate) use suggest::suggest;

const RATE: usize = 48_000;
/// One line per `review` flag: what it means, the usual fix and the guide
/// topic that goes deeper. Text only; nothing here changes a measurement.
const ADVICE: [(&str, &str); 5] = [
    (
        "pulse_energy_dip",
        "A layer that carried a pulse stopped and the mix fell 3 dB or more: if the break is not meant, bring the pulse back or let another part carry it; if it is meant, leave it. More: phyzome guide diagnose",
    ),
    (
        "level_step_down",
        "The mix is 3 dB or more quieter than the window before: check it is a planned rest, drop or fade before raising a gain; compare the stems of both windows. More: phyzome guide diagnose",
    ),
    (
        "silent_with_gates",
        "Notes are scored here but the mix is silent: check the mix belongs to this score, then mute, gain lanes and zero gains before changing notes. More: phyzome guide diagnose",
    ),
    (
        "check_mono",
        "Folded to mono the window keeps less than half its power, so left and right partly cancel: find the layer that causes it (width above 1, strongly stereo echoes or chorus, low side energy) and narrow it with width or bass_mono_hz. More: phyzome guide mixing",
    ),
    (
        "check_adjacent_pitches",
        "Two pitched notes a semitone apart overlap for 80 ms or more: listen in context; if it is unwanted, move one an octave, shorten it or try suggest. More: phyzome guide harmony",
    ),
];
const WINDOW: usize = 4 * RATE;

pub(crate) fn catalog() -> Value {
    json!({
        "diagnose":{"usage":"diagnose FILE [MIX.wav]","window_s":4,
            "wav":"PHYZOME 48000 Hz stereo PCM24, score plus any render tail; origin assumed",
            "reports":["windows","returns"],"read_only":true},
        "suggest":{"usage":"suggest FILE JSON","read_only":true,
            "example":{"layer":"bed","from":0,"at":4,"range":[48,76]},
            "bounds":"2..6 active pitches at both beats; inclusive MIDI range spans <=36 semitones",
            "writes":"none; review ops with diff and guard edit with revision"}
    })
}

fn snapshot(path: &Path) -> Result<(Project, Value), String> {
    let mut v = store::snapshot(path, None)?;
    let p = serde_json::from_value(v["project"].take()).map_err(|e| e.to_string())?;
    Ok((p, v["revision"].take()))
}

fn pitched(layer: &Layer) -> bool {
    !matches!(
        layer.voice.as_str(),
        "kick" | "hat" | "snare" | "thump" | "rim" | "tick"
    )
}

#[derive(Clone, Copy)]
struct Gate<'a> {
    layer: &'a str,
    index: usize,
    note: Note,
}

impl Gate<'_> {
    fn off(self) -> f64 {
        self.note.beat + self.note.len
    }
    fn identity(self) -> Value {
        json!({"layer":self.layer,"index":self.index,"key":self.note.key})
    }
}

fn classes(mask: u16) -> Vec<u8> {
    (0..12).filter(|&i| mask & (1_u16 << i) != 0).collect()
}

// Count pitch-class set transitions, not individual note-ons. Simultaneous
// departures and arrivals are one boundary; same-class retriggers aren't churn.
fn harmony(gates: &[Gate<'_>], start: f64, end: f64, previous: u16, p: &Project) -> (Value, u16) {
    let mut events = vec![];
    let mut carried = vec![];
    let mut clashes = vec![];
    let mut longest: [Option<Gate<'_>>; 128] = [None; 128];
    for &g in gates {
        let on = start.max(g.note.beat);
        let off = end.min(g.off());
        let key = usize::from(g.note.key);
        events.push((on, key % 12, 1));
        if before(off, end) {
            events.push((off, key % 12, -1));
        }
        if before(g.note.beat, start) {
            carried.push(g.identity());
        }
        // Earlier active neighbour with the latest release, not all pairs.
        for other in [key.checked_sub(1), Some(key + 1)].into_iter().flatten() {
            if clashes.len() < 4
                && let Some(&Some(a)) = longest.get(other)
                && if p.clock().variable() {
                    p.clock().frames(off.min(a.off())) - p.clock().frames(on) >= 0.08 * RATE as f64
                } else {
                    (off.min(a.off()) - on) * 60. / p.bpm >= 0.08
                }
            {
                clashes.push(json!({"start_beat":on,"end_beat":off.min(a.off()),
                    "voices":[a.identity(),g.identity()]}));
            }
        }
        if longest[key].is_none_or(|a| before(a.off(), g.off())) {
            longest[key] = Some(g);
        }
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut counts = [0_i32; 12];
    let mut entry = 0_u16;
    let mut mask = 0_u16;
    let mut churn = 0;
    // Sorted endpoints can differ by a few ulps when one is a computed off.
    for group in events.chunk_by(|a, b| !before(a.0, b.0)) {
        let old = mask;
        for &(_, pc, delta) in group {
            counts[pc] += delta;
            if counts[pc] > 0 {
                mask |= 1_u16 << pc;
            } else {
                mask &= !(1_u16 << pc);
            }
        }
        if !before(start, group[0].0) {
            entry = mask;
        } else if old != mask {
            churn += 1;
        }
    }
    let pedal = gates
        .iter()
        .min_by_key(|g| g.note.key)
        .filter(|g| !before(start, g.note.beat) && !before(g.off(), end) && !before(g.note.len, 4.))
        .map(|g| g.identity());
    let bass = gates
        .iter()
        .filter(|g| !before(start, g.note.beat))
        .map(|g| g.note.key)
        .min();
    let thirds = bass.map(|key| {
        let has = |offset: u8| entry & (1_u16 << ((key + offset) % 12)) != 0;
        match (has(3), has(4)) {
            (true, false) => "minor_third",
            (false, true) => "major_third",
            (true, true) => "both_ambiguous",
            (false, false) => "neither_open",
        }
    });
    let reading = match (entry.count_ones(), churn) {
        (0, 0) => "no_pitched_gates",
        (_, 0) => "unchanged_pitch_classes",
        _ => "changing_pitch_classes",
    };
    (
        json!({
            "entry_classes":classes(entry),"exit_classes":classes(mask),
            "entry_lowest_key":bass,"thirds_above_lowest":thirds,
            "common_at_boundary":classes(entry & previous),
            "carried_count":carried.len(),"carried_examples":carried.iter().take(8).collect::<Vec<_>>(),
            "pedal_candidate":pedal,"class_changes":churn,"reading":reading,
            "possible_semitone_clashes":clashes
        }),
        mask,
    )
}

struct Context {
    starts: usize,
    repeated: Vec<bool>,
    exit: u16,
    level: Option<f64>,
}

fn window(
    p: &Project,
    start: f64,
    end: f64,
    full: bool,
    audio: Option<wav::Levels>,
    prev: &mut Context,
) -> Value {
    let mut spans = vec![];
    let mut pitched_gates = vec![];
    let mut total = 0_usize;
    let mut repeated = vec![false; p.layers.len()];
    let mut held = 0;
    let mut layers = json!({});
    let mut lost = vec![];
    for (i, l) in p.layers.iter().enumerate().filter(|(_, l)| !p.muted(l)) {
        let mut attacks = BTreeSet::new();
        let mut count = 0_usize;
        for (index, &note) in l.notes.iter().enumerate() {
            let off = note.beat + note.len;
            if !before(note.beat, end) || !before(start, off) {
                continue;
            }
            if !before(note.beat, start) {
                count += 1;
                attacks.insert(tick(note.beat));
            }
            if !before(start, note.beat) && !before(off, end) {
                held += 1;
            }
            spans.push((start.max(note.beat), end.min(off)));
            if pitched(l) {
                pitched_gates.push(Gate {
                    layer: &l.id,
                    index,
                    note,
                });
            }
        }
        total += count;
        layers[&l.id] = json!(count);
        // A single thick chord or short roll is not evidence of a pulse.
        repeated[i] = attacks.len() >= 4 && {
            let first = *attacks.first().unwrap();
            let last = *attacks.last().unwrap();
            if p.clock().variable() {
                let at = |t| {
                    p.clock()
                        .frames(f64::from(t) / f64::from(crate::model::PPQ))
                };
                at(last) - at(first) >= 1.5 * RATE as f64
            } else {
                last - first >= tick(p.bpm / 40.)
            }
        };
        if full && prev.repeated[i] && count == 0 {
            lost.push(&l.id);
        }
    }
    let prior = prev.starts;
    let pulse_drop = full && prior >= 8 && total * 2 <= prior && !lost.is_empty();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut through = start;
    let mut uncovered = 0.;
    let mut gap = (start, start);
    // Count only real gaps, including the one after the final gate. A
    // computed off and an adjacent literal onset cover the join exactly.
    for (on, off) in spans.iter().copied().chain([(end, end)]) {
        if before(through, on) {
            uncovered += on - through;
            if on - through > gap.1 - gap.0 {
                gap = (through, on);
            }
        }
        through = through.max(off);
    }
    let coverage = (1. - uncovered / (end - start)).max(0.);
    let state = if total > 0 {
        "attacks"
    } else if held > 0 {
        "sustain"
    } else if !spans.is_empty() {
        "carry_then_rest"
    } else {
        "score_rest"
    };
    pitched_gates.sort_by(|a, b| a.note.beat.total_cmp(&b.note.beat));
    let (harmony, exit) = harmony(&pitched_gates, start, end, prev.exit, p);
    let density = if p.clock().variable() {
        total as f64 * RATE as f64 / (p.clock().frames(end) - p.clock().frames(start))
    } else {
        total as f64 * p.bpm / (60. * (end - start))
    };
    let level = audio.as_ref().and_then(|a| a.rms_dbfs);
    let delta = level.zip(prev.level).map(|(now, prior)| now - prior);
    let drop = full
        && audio.is_some()
        && prev.level.is_some_and(|v| v >= -60.)
        && delta.is_none_or(|d| d <= -3.);
    let mut review = vec![];
    if drop && pulse_drop {
        review.push("pulse_energy_dip");
    } else if drop {
        review.push("level_step_down");
    }
    if audio.is_some() && level.is_none() && !spans.is_empty() {
        review.push("silent_with_gates");
    }
    if audio
        .as_ref()
        .and_then(|a| a.fold_power_ratio)
        .is_some_and(|ratio| ratio < 0.5)
    {
        review.push("check_mono");
    }
    if !harmony["possible_semitone_clashes"]
        .as_array()
        .unwrap()
        .is_empty()
    {
        review.push("check_adjacent_pitches");
    }
    let sections: Vec<_> = p
        .memory
        .iter()
        .flat_map(|m| &m.sections)
        .filter(|s| before(s.start, end) && before(start, s.end))
        .map(|s| &s.id)
        .collect();
    *prev = Context {
        starts: total,
        repeated,
        exit,
        level,
    };
    json!({
        "start_beat":start,"end_beat":end,"sections":sections,
        "starts":total,"starts_by_layer":layers,"starts_per_second":density,
        "held":held,"state":state,"gate_coverage":coverage,
        "longest_rest_beats":before(gap.0,gap.1).then_some([gap.0,gap.1]),
        "layers_losing_attacks":lost,"pulse_drop":pulse_drop,"harmony":harmony,
        "audio":audio,"rms_delta_db":delta,"review":review
    })
}

pub(crate) fn report(path: &Path, mix: Option<&Path>) -> Result<Value, String> {
    let (p, revision) = snapshot(path)?;
    let clock = p.clock();
    let frames = clock.frame(p.beats);
    let mut meter = mix
        .map(|file| wav::Meter::open(file, crate::audio::grid(&p).1))
        .transpose()?;
    let mut prev = Context {
        starts: 0,
        repeated: vec![false; p.layers.len()],
        exit: 0,
        level: None,
    };
    let loudness = meter.as_ref().map(|m| m.loudness());
    let mut windows = vec![];
    for start in (0..frames).step_by(WINDOW) {
        let end = (start + WINDOW).min(frames);
        let last = if end == frames {
            p.beats
        } else {
            clock.beat(end as f64)
        };
        let audio = meter.as_mut().map(|m| m.window(start, end));
        let mut row = window(
            &p,
            clock.beat(start as f64),
            last,
            end - start == WINDOW,
            audio,
            &mut prev,
        );
        row["start_s"] = json!(start as f64 / RATE as f64);
        row["end_s"] = json!(end as f64 / RATE as f64);
        windows.push(row);
    }
    Ok(json!({
        "revision":revision,"bpm":p.bpm,"window_s":4,"score_frames":frames,
        "audio_alignment":mix.map(|_|if crate::audio::tail_seconds(&p)==0 {"Duration and format checked; same origin and matching take assumed, not proven. No tail."}else{"Duration and format checked; same origin and matching take assumed, not proven. Four-second tail excluded."}),
        "scope":"Unmuted score gates, not release tails or audible voice counts. Pitched sets exclude drums. No inferred root, mode or quality score.",
        "loudness":loudness,
        "bands":meter.as_ref().map(|m| json!({
            "edges_hz": bands::EDGES, "names": bands::NAMES,
            "filter": "8th-order Butterworth at each edge (48 dB per octave); a middle band is a high-pass at its lower edge, then a low-pass at its upper edge; -3 dB at each edge",
            "level": "mean power of the two channels, dBFS, per window in windows[].audio.bands_dbfs",
            "score_dbfs": m.band_totals(),
            "legacy": "low_dbfs: one-pole low-pass at 120 Hz (6 dB per octave); high_dbfs: the signal minus a one-pole low-pass at 2 kHz (6 dB per octave), so on bass material it is mostly low-frequency leakage; high_to_full_db: high power over full power",
        })),
        "windows":windows,"returns":returns::find(&p),
        "review_guide":{
            "pulse_energy_dip":"Compare lost attacks and level against adjacent windows; keep a deliberate break.",
            "level_step_down":"Check for a planned rest or fade before changing level.",
            "silent_with_gates":"Check pairing, intentional gain automation and mute routing before changing notes.",
            "check_mono":"Compare the same stems folded to mono; inspect low-side energy.",
            "check_adjacent_pitches":"Compare these overlapping semitones in context; tension may be intended."
        },
        "advice":ADVICE.iter().map(|(flag, line)| (flag.to_string(), json!(line))).collect::<serde_json::Map<_, _>>()
    }))
}
