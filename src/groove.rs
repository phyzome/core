//! Move the starts of notes already written: swing, a constant early or late
//! offset and a small spread. Writes ordinary notes; the score keeps nothing
//! of how they got there.
use crate::model::{PPQ, Project, clip, present, range, tick};
use serde::Deserialize;

pub(crate) const SWING: [f64; 2] = [0.5, 0.75];
pub(crate) const STEP: [f64; 2] = [0.125, 1.];
pub(crate) const LATE_MS: [f64; 2] = [-200., 200.];
pub(crate) const SPREAD_MS: [f64; 2] = [0., 100.];
pub(crate) const DEFAULT_STEP: f64 = 0.5;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Groove {
    layer: String,
    #[serde(default)]
    start: f64,
    #[serde(default, deserialize_with = "present")]
    end: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    swing: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    step: Option<f64>,
    #[serde(default)]
    late_ms: f64,
    #[serde(default)]
    spread_ms: f64,
    #[serde(default, deserialize_with = "present")]
    seed: Option<u64>,
}

/// From -1 to 1, small values likelier. Drawn from the note itself, so other
/// notes, and their order in the score, change nothing here.
fn draw(seed: u64, layer: &str, beat: f64, key: u8) -> f64 {
    let mut hash = blake3::Hasher::new();
    hash.update(&seed.to_le_bytes());
    hash.update(&beat.to_le_bytes());
    hash.update(&[key]);
    hash.update(layer.as_bytes());
    let hash = hash.finalize();
    let half = |i: usize| {
        f64::from(u32::from_le_bytes(
            hash.as_bytes()[i..i + 4].try_into().unwrap(),
        ))
    };
    (half(0) + half(4)) / 4294967296. - 1.
}

/// To a millionth of a beat, so that the score stays readable.
fn micro(beat: f64) -> f64 {
    (beat * 1e6).round() / 1e6
}

pub(crate) fn apply(project: &mut Project, t: Groove) -> Result<(), String> {
    let beats = project.beats;
    let end = t.end.unwrap_or(beats);
    if !(0. <= t.start && t.start < end && end <= beats) {
        return Err(format!(
            "start, end: expected 0 <= start < end <= project beats ({beats}), got start {}, end {end}",
            t.start
        ));
    }
    let (swing, step) = (t.swing.unwrap_or(0.5), t.step.unwrap_or(DEFAULT_STEP));
    range("swing", swing, SWING[0], SWING[1])?;
    range("step", step, STEP[0], STEP[1])?;
    range("late_ms", t.late_ms, LATE_MS[0], LATE_MS[1])?;
    range("spread_ms", t.spread_ms, SPREAD_MS[0], SPREAD_MS[1])?;
    if t.step.is_some() && t.swing.is_none() {
        return Err("step: only with swing".into());
    }
    if swing == 0.5 && t.late_ms == 0. && t.spread_ms == 0. {
        return Err("give at least one of swing above 0.5, late_ms and spread_ms".into());
    }
    let index = project
        .layers
        .iter()
        .position(|l| l.id == t.layer)
        .ok_or_else(|| {
            format!(
                "unknown layer: {}; layers: {}",
                clip(&t.layer),
                crate::edit::layer_ids(project)
            )
        })?;
    let layer = &project.layers[index];
    let seed = t.seed.unwrap_or(project.seed);
    let clock = project.clock();
    let later = |beat: f64, ms: f64| {
        if ms == 0. {
            return beat;
        }
        micro(clock.beat((clock.frames(beat) + ms * 48.).max(0.)))
    };

    let old: Vec<(f64, f64)> = layer
        .notes
        .iter()
        .map(|n| (n.beat, n.beat + n.len))
        .collect();
    let mut new = old.clone();
    let mut inside = false;
    for (n, new) in layer.notes.iter().zip(&mut new) {
        if !(t.start..end).contains(&n.beat) {
            continue;
        }
        inside = true;
        let (mut on, mut off) = *new;
        // The second step of a pair is played late. A note that ended within
        // the pair moves with it as far as the pair goes.
        let pair = (on / (2. * step)).floor() * 2. * step;
        if (on - pair - step).abs() <= step / 10. {
            let shift = (swing - 0.5) * 2. * step;
            on = micro(on + shift);
            if tick(off) <= tick(pair + 2. * step) {
                off = micro(off + shift).min(pair + 2. * step);
            }
        }
        // A note at the very start cannot come earlier, so its end stays too.
        let ms = (t.late_ms + t.spread_ms * draw(seed, &t.layer, n.beat, n.key))
            .max(-clock.frames(on) / 48.);
        *new = (later(on, ms), later(off, ms).min(beats));
    }
    if !inside {
        return Err(format!(
            "start, end: no onsets in groove window [{}, {end}) on layer {}",
            t.start, t.layer
        ));
    }
    if new == old && swing == 0.5 {
        return Err("late_ms, spread_ms: no note in the window would move; one at beat 0 cannot come earlier".into());
    }
    if new == old {
        return Err(format!(
            "swing: no note in [{}, {end}) starts on the second of two steps of {step} beats",
            t.start
        ));
    }

    // A note that ended where another began still does, and none runs into the
    // next on its key, or on a legato layer into the next at all: there a join
    // or a gap changes how the next note is struck.
    let legato = layer.performance.is_some_and(|p| p.legato);
    let mut order: Vec<usize> = (0..old.len()).collect();
    order.sort_by(|&a, &b| old[a].0.total_cmp(&old[b].0));
    for (at, &i) in order.iter().enumerate() {
        let off = tick(old[i].1);
        let rest = &order[at + 1..];
        let after = |j: &&usize| tick(old[**j].0) > tick(old[i].0);
        let same = |&&j: &&usize| layer.notes[j].key == layer.notes[i].key;
        let moved = |&&j: &&usize| new[i] != old[i] || new[j].0 != old[j].0;
        let next = rest.iter().filter(after).find(|j| legato || same(j));
        let next = next.filter(moved);
        let again = rest.iter().filter(after).find(same);
        let again = again.map(|&j| new[j].0);
        let touching = rest.iter().filter(|&&j| tick(old[j].0) == off);
        let touching = touching.filter(moved);
        if let Some(to) = touching.map(|&j| new[j].0).min_by(f64::total_cmp) {
            new[i].1 = to;
        }
        if let Some(&j) = next {
            let (from, to) = (tick(old[j].0), new[j].0);
            if off < from {
                let gap = (old[j].0 - old[i].1).min(2. / f64::from(PPQ));
                new[i].1 = new[i].1.min(if legato { to - gap } else { to });
            } else {
                new[i].1 = if off == from { to } else { new[i].1.max(to) };
            }
        }
        // Following the next note must not carry it into its own key again.
        if let Some(to) = again.filter(|&to| tick(new[i].1) > tick(to)) {
            new[i].1 = to;
        }
    }
    for (i, &(on, off)) in new.iter().enumerate() {
        if tick(off) <= tick(on) {
            return Err(format!(
                "notes[{i}] (beat {}, key {}) would have no length left before the next note or the end of the score; use a smaller swing, late_ms or spread_ms, or another window",
                old[i].0, layer.notes[i].key
            ));
        }
    }
    for ((note, old), new) in project.layers[index].notes.iter_mut().zip(old).zip(new) {
        if new != old {
            note.beat = new.0;
            // Rounded only to drop floating-point noise, never past the end.
            let len = new.1 - new.0;
            note.len = if (micro(len) - len).abs() < 1e-9 {
                micro(len)
            } else {
                len
            };
        }
    }
    Ok(())
}
