//! Look for evidence in the playable events, not for presumed replay history.
use crate::model::{Note, Project};
use serde_json::{Value, json};

const EPS: f64 = 1e-9;
const MAX_MATCHES: usize = 64;

fn ordered(notes: &[Note]) -> Vec<(usize, Note)> {
    let mut rows: Vec<_> = notes.iter().copied().enumerate().collect();
    rows.sort_by(|(_, a), (_, b)| a.beat.total_cmp(&b.beat).then(a.key.cmp(&b.key)));
    rows
}

fn compare(
    template: &[(usize, Note)],
    actual: &[(usize, Note)],
    start: f64,
) -> Option<(i16, i16, Option<usize>)> {
    // Either the first attack corresponds to the first template event,
    // or one omitted event preceded it.
    for &(_, head) in template.iter().take(1 + template.len() - actual.len()) {
        let delta = |a: u8, b: u8| i16::from(a) - i16::from(b);
        let pitch = delta(actual[0].1.key, head.key);
        let velocity = delta(actual[0].1.vel, head.vel);
        let mut matched = 0;
        let mut omitted = None;
        for &(index, expected) in template {
            if let Some(&(_, n)) = actual.get(matched)
                && (n.beat - start - expected.beat).abs() <= EPS
                && (n.len - expected.len).abs() <= EPS
                && delta(n.key, expected.key) == pitch
                && delta(n.vel, expected.vel) == velocity
            {
                matched += 1;
            } else if omitted.replace(index).is_some() {
                break;
            }
        }
        if matched == actual.len() && omitted.is_some() == (actual.len() < template.len()) {
            return Some((pitch, velocity, omitted));
        }
    }
    None
}

pub(super) fn find(p: &Project) -> Value {
    let mut matches = vec![];
    let mut work = 0;
    let mut truncated = false;
    if let Some(memory) = &p.memory {
        'search: for layer in p
            .layers
            .iter()
            .filter(|l| !p.muted(l) && !l.notes.is_empty())
        {
            let notes = ordered(&layer.notes);
            let mut through = vec![0_f64];
            for (_, n) in &notes {
                through.push(through.last().unwrap().max(n.beat + n.len));
            }
            for motif in &memory.motifs {
                let reference = ordered(&motif.notes);
                let count = reference.len();
                let mut starts = Vec::new();
                for (_, n) in &notes {
                    starts.push(n.beat - reference[0].1.beat);
                    if count > 2 {
                        starts.push(n.beat - reference[1].1.beat);
                    }
                }
                starts.sort_by(f64::total_cmp);
                starts.dedup_by(|a, b| (*a - *b).abs() <= EPS);
                for start in starts {
                    let start = if start.abs() <= EPS { 0. } else { start };
                    let end = start + motif.beats;
                    if start < 0. || end > p.beats + EPS {
                        continue;
                    }
                    let lo = notes.partition_point(|(_, n)| n.beat < start - EPS);
                    let hi = notes.partition_point(|(_, n)| n.beat < end - EPS);
                    let n = hi - lo;
                    if through[lo] > start + EPS
                        || through[hi] > end + EPS
                        || !(n == count || (n >= 2 && n + 1 == count))
                    {
                        continue;
                    }
                    work += count;
                    if work > 2_000_000 || matches.len() == MAX_MATCHES {
                        truncated = true;
                        break 'search;
                    }
                    if let Some((transpose, velocity_delta, omitted)) =
                        compare(&reference, &notes[lo..hi], start)
                    {
                        let exact = transpose == 0 && velocity_delta == 0 && omitted.is_none();
                        matches.push(json!({"motif":motif.id,"layer":layer.id,"start_beat":start,"end_beat":end,
                            "kind":if exact {"exact"} else {"variant"},"transpose":transpose,
                            "velocity_delta":velocity_delta,"omitted_index":omitted}));
                    }
                }
            }
        }
    }
    json!({"matches":matches,"truncated":truncated})
}
