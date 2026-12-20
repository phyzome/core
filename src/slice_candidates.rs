//! Read-only analysis of at most 30 seconds of decoded, converted stereo.
//! All positions are in the clip clock. Never average channels for click tests.
use crate::vocal_pitch::{self, Note};
use serde::Serialize;
use serde_json::{Value, json};

type Frame = [f32; 2];
const BLOCK: usize = 48; // 1 ms
const WINDOW: usize = 96;
const MIN_CUT: usize = 480;
const MIN_LOOP: usize = 4800;

#[derive(Serialize, Debug)]
struct Candidate {
    start_frame: usize,
    end_frame: usize,
    confidence: f64,
}

#[derive(Clone, Serialize, Debug)]
struct Attack {
    frame: usize,
    confidence: f64,
}

fn energy([l, r]: Frame) -> f64 {
    (f64::from(l).powi(2) + f64::from(r).powi(2)) * 0.5
}

fn power(x: &[Frame]) -> f64 {
    x.iter().copied().map(energy).sum::<f64>() / x.len().max(1) as f64
}

// Find 6 dB rises in 2 ms, using longer history so a sustained bass
// waveform coming out of a zero crossing doesn't retrigger every cycle.
fn attacks(x: &[Frame], blocks: &[f64], floor: f64) -> Vec<Attack> {
    let mut peaks = Vec::new();
    for i in 0..blocks.len() {
        let history = &blocks[i.saturating_sub(24)..i];
        let baseline = history.iter().sum::<f64>() / history.len().max(1) as f64;
        let before = blocks[i.saturating_sub(2)..i].iter().sum::<f64>() * 0.5;
        let after = (blocks[i] + blocks.get(i + 1).unwrap_or(&0.)) * 0.5;
        let ratio = after / before.max(baseline).max(1e-12);
        if after >= floor && ratio >= 4. {
            peaks.push((i * BLOCK, ratio));
        }
    }
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut hits: Vec<Attack> = Vec::new();
    // Keep the full strike mask for edge and loop vetoes even when the
    // public shortlist fills. At most one hit per 480 frames.
    let mut blocked = vec![false; x.len()];
    for (center, _) in peaks {
        if blocked[center.saturating_sub(WINDOW)..=(center + WINDOW).min(x.len() - 1)]
            .iter()
            .all(|&taken| taken)
        {
            continue;
        }
        // Slide at single-frame resolution. Prefer the latest point on
        // a plateau so an isolated impulse is located at the impulse.
        let lo = center.saturating_sub(WINDOW);
        let sum = |s: &[Frame]| s.iter().copied().map(energy).sum::<f64>();
        let mut left = sum(&x[lo.saturating_sub(WINDOW)..lo]);
        let mut right = sum(&x[lo..(lo + WINDOW).min(x.len())]);
        let mut best = 0.;
        let mut frame = lo;
        for i in lo..(center + WINDOW + 1).min(x.len()) {
            let ratio = right / left.max(1e-12);
            if right >= floor * WINDOW as f64 && ratio >= best {
                best = ratio;
                frame = i;
            }
            left += energy(x[i]);
            right -= energy(x[i]);
            if i >= WINDOW {
                left -= energy(x[i - WINDOW]);
            }
            if let Some(&v) = x.get(i + WINDOW) {
                right += energy(v);
            }
        }
        if best >= 4. && !blocked[frame] {
            blocked[frame.saturating_sub(479)..(frame + 480).min(x.len())].fill(true);
            hits.push(Attack {
                frame,
                confidence: (best.log10() / 3.).min(1.),
            });
        }
    }
    hits
}

fn regions(blocks: &[f64], floor: f64, n: usize) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (i, &p) in blocks.iter().enumerate() {
        if p < floor {
            continue;
        }
        let start = i * BLOCK;
        let end = (start + BLOCK).min(n);
        if let Some(last) = runs.last_mut()
            && start - last.1 <= 8 * BLOCK
        {
            last.1 = end;
        } else {
            runs.push((start, end));
        }
    }
    runs.sort_by_key(|&(a, b)| std::cmp::Reverse(b - a));
    runs.truncate(64);
    runs
}

// Minimax on both neighbours of a boundary. Hard ceiling as well as
// relative cost: a loud DC offset must never get through as a safe cut.
fn edge(x: &[Frame], p: usize, earliest: usize, latest: usize) -> (usize, f64) {
    let lo = p.saturating_sub(BLOCK);
    let hi = (p + BLOCK).min(x.len());
    let (q, peak) = (lo.max(earliest)..=hi.min(latest))
        .map(|q| {
            let peak = x[q.saturating_sub(1)..(q + 1).min(x.len())]
                .iter()
                .flatten()
                .map(|s| s.abs())
                .fold(0., f32::max);
            (q, f64::from(peak))
        })
        .min_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then(a.0.abs_diff(p).cmp(&b.0.abs_diff(p)))
        })
        .unwrap();
    let limit = (power(&x[lo..hi]).sqrt() * 0.35).clamp(0.001, 0.04);
    (q, peak / limit)
}

fn cuts(x: &[Frame], runs: &[(usize, usize)], hits: &[Attack], floor: f64) -> Vec<Candidate> {
    let mut out = Vec::new();
    for &(a, b) in runs {
        let latest = |lo: usize, hi: usize| {
            hits.iter()
                .map(|h| h.frame)
                .find(|&p| (lo..=hi).contains(&p))
                .unwrap_or(x.len())
        };
        // On a noisy bed the 2 ms onset window can peak more than a
        // block before an impulse. Still keep the cut ahead of it.
        let onset = latest(a.saturating_sub(WINDOW), a + WINDOW);
        let mut edges = vec![edge(x, a.min(onset), 0, onset)];
        // Keep the full RMS window, but never give the previous slice
        // part of a strike just because a quieter crossing follows it.
        edges.extend(
            hits.iter()
                .map(|h| h.frame)
                .filter(|&p| p >= a + BLOCK && p < b)
                .map(|p| edge(x, p, 0, p)),
        );
        // Keep isolated impulses useful by including quiet post-roll.
        // Never extend a leading fragment across an internal strike.
        let last = edges.last().unwrap().0;
        let target = last + MIN_CUT;
        let tail = if b < target
            && target <= x.len()
            && latest(b, target) >= target
            && x[b..target].chunks(BLOCK).all(|s| power(s) < floor)
        {
            target
        } else {
            b
        };
        // Keep the full risk window, but don't let a quieter pair just
        // before the minimum steal a valid tail.
        let finish = edge(x, tail, target.min(tail), latest(tail, tail + BLOCK));
        // At EOF there may be no room for post-roll. Keep a final
        // strike with its predecessor rather than waiting for another edge.
        if finish.0 < target
            && finish.1 < 1.
            && edges.len() >= 2
            && hits.iter().any(|h| (last..finish.0).contains(&h.frame))
            && hits
                .iter()
                .any(|h| (edges[edges.len() - 2].0..last).contains(&h.frame))
        {
            edges.pop();
        }
        edges.push(finish);
        let mut first = edges[0];
        for &(end, right) in &edges[1..] {
            let (start, left) = first;
            // A pre-strike crossing can shorten a real hit below 10 ms.
            // Carry it forward, but discard unstruck leading fragments.
            if end < start + MIN_CUT
                && left < 1.
                && hits.iter().any(|h| (start..end).contains(&h.frame))
            {
                continue;
            }
            first = (end, right);
            let risk = left.max(right);
            if risk >= 1. || end < start + MIN_CUT || power(&x[start..end]) < floor / 16. {
                continue;
            }
            let strength = hits
                .iter()
                .find(|h| h.frame.abs_diff(start) <= WINDOW)
                .map_or(0., |h| h.confidence);
            out.push(Candidate {
                start_frame: start,
                end_frame: end,
                confidence: (1. - risk) * (0.8 + 0.2 * strength),
            });
        }
    }
    rank(&mut out, 32);
    out
}

fn rank(rows: &mut Vec<Candidate>, limit: usize) {
    rows.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then(a.start_frame.cmp(&b.start_frame))
            .then(a.end_frame.cmp(&b.end_frame))
    });
    rows.truncate(limit);
}

// Both sides have 2 ms of real context. Compare continuation, including
// the final *included* sample, and the signed turn across the splice.
fn seam(x: &[Frame], a: usize, b: usize, floor: f64) -> Option<f64> {
    let first = &x[a - WINDOW..a + WINDOW];
    let last = &x[b - WINDOW..b + WINDOW];
    if power(first).min(power(last)) < floor {
        return None;
    }
    let mut worst = 0_f64;
    let mut moving = false;
    for ch in 0..2 {
        let v = |i: usize| f64::from(x[i][ch]);
        let mut sum = 0.;
        let mut squares = 0.;
        let mut diff = 0.;
        for (l, r) in first.iter().zip(last) {
            let (u, v) = (f64::from(l[ch]), f64::from(r[ch]));
            sum += u + v;
            squares += u * u + v * v;
            diff += (u - v).powi(2);
        }
        // A shared DC offset must not buy a larger click allowance.
        // Keep the actual differences uncentred to catch a change in DC.
        let count = (4 * WINDOW) as f64;
        let variance = squares / count - (sum / count).powi(2);
        let rms = variance.max(1e-8).sqrt();
        let mut step = 0_f64;
        let mut curvature = 0_f64;
        for w in first.windows(3).chain(last.windows(3)) {
            let d = f64::from(w[1][ch]) - f64::from(w[0][ch]);
            step = step.max(d.abs());
            curvature = curvature.max((f64::from(w[2][ch]) - f64::from(w[1][ch]) - d).abs());
        }
        moving |= step > 1e-5 && variance >= 1e-6;
        let jump = v(a) - v(b - 1);
        let turn = (jump - (v(b - 1) - v(b - 2)))
            .abs()
            .max((v(a + 1) - v(a) - jump).abs());
        let continuation = (v(a) - v(b)).abs().max((v(a - 1) - v(b - 1)).abs());
        worst = worst
            .max((diff / (2 * WINDOW) as f64).sqrt() / (0.22 * rms))
            .max(continuation / (0.22 * rms).min(0.04))
            .max(turn / (2.5 * curvature.max(0.002 * rms)))
            .max((jump.abs() / step.max(0.02 * rms) - 1.).max(0.));
    }
    (moving && worst < 1.).then_some(1. - worst)
}

fn mismatch(x: &[Frame], a: usize, b: usize, stride: usize) -> f64 {
    (0..WINDOW)
        .step_by(stride)
        .map(|i| energy([x[a + i][0] - x[b + i][0], x[a + i][1] - x[b + i][1]]))
        .sum()
}

fn loops(
    x: &[Frame],
    runs: &[(usize, usize)],
    hits: &[Attack],
    blocks: &[f64],
    floor: f64,
    notes: &[Note],
) -> Vec<Candidate> {
    let mut out = Vec::new();
    // Four longest active regions, eight anchors each. Search a 60 ms
    // band per duration, first at stride eight then at single frames.
    for &(lo, hi) in runs.iter().take(4) {
        if hi - lo < MIN_LOOP + 480 {
            continue;
        }
        let space = hi - lo - MIN_LOOP - 480;
        for offset in (0..=space).step_by((space + 1).div_ceil(8)) {
            let a = lo + 240 + offset;
            for base in [4800, 9600, 24000, 48000, 96000, 192000, 381120] {
                let start = a + base;
                let stop = (start + 2880).min(hi - 240);
                if start > stop {
                    break;
                }
                let coarse = (start..=stop)
                    .step_by(8)
                    .min_by(|&u, &v| mismatch(x, a, u, 8).total_cmp(&mismatch(x, a, v, 8)))
                    .unwrap();
                let b = (start.max(coarse - 8)..=stop.min(coarse + 8))
                    .min_by(|&u, &v| mismatch(x, a, u, 1).total_cmp(&mismatch(x, a, v, 1)))
                    .unwrap();
                if hits.iter().any(|h| (a - 240..b + 240).contains(&h.frame)) {
                    continue;
                }
                let span = &blocks[a / BLOCK..b.div_ceil(BLOCK)];
                if span.iter().filter(|&&p| p >= floor).count() * 100 < span.len() * 85 {
                    continue;
                }
                let mut pitches = notes
                    .iter()
                    .filter(|n| n.start_frame < b && n.end_frame > a);
                if let Some(first) = pitches.next()
                    && pitches.any(|n| n.hz.max(first.hz) > 1.2 * n.hz.min(first.hz))
                {
                    continue;
                }
                if let Some(confidence) = seam(x, a, b, floor) {
                    out.push(Candidate {
                        start_frame: a,
                        end_frame: b,
                        confidence,
                    });
                }
            }
        }
    }
    rank(&mut out, 16);
    out
}

fn span(a: usize, b: usize, confidence: f64, reason: &str) -> Value {
    json!({"start_frame":a,"end_frame":b,"start_seconds":a as f64 / 48000.,
        "end_seconds":b as f64 / 48000.,"confidence":confidence,"reason":reason})
}

fn pitch(row: &mut Value, n: &Note) {
    row["hz"] = json!(n.hz.clamp(65., 1100.));
    row["midi"] = json!(n.midi);
    row["cents"] = json!(n.cents);
}

// Classify 10 ms cells. First-difference energy weights each frequency
// by 4 sin²(pi f / rate); normalising removes the dependence on level.
fn classify(x: &[Frame], analysis: &vocal_pitch::Analysis, floor: f64) -> Vec<Value> {
    let mut groups: Vec<(usize, usize, &str)> = Vec::new();
    for cell in &analysis.observations {
        let (a, b) = (cell.start_frame, cell.end_frame);
        let samples = &x[a..b];
        let mean = power(samples);
        if mean < floor {
            continue;
        }
        let peak = samples.iter().copied().map(energy).fold(0., f64::max);
        let brightness = samples
            .windows(2)
            .map(|w| energy([w[1][0] - w[0][0], w[1][1] - w[0][1]]))
            .sum::<f64>()
            / (samples.len() as f64 * mean);
        // A high crest alone is common in sustained random noise. Require
        // a concentrated burst in a pair of adjacent millisecond blocks.
        let burst = || {
            (0..samples.len()).step_by(BLOCK).any(|i| {
                let part = &samples[i..(i + WINDOW).min(samples.len())];
                power(part) * part.len() as f64 > 0.5 * mean * samples.len() as f64
            })
        };
        let kind = if peak > 16. * mean && burst() {
            "percussive"
        } else if brightness > 1. {
            "unvoiced_consonant"
        } else if let Some(midi) = cell.midi {
            if !analysis
                .notes
                .iter()
                .any(|n| n.start_frame <= a && a < n.end_frame && (midi - n.midi).abs() <= 0.5)
            {
                continue;
            }
            "stable_vowel"
        } else if brightness > 0.01 && mean < floor * 100. {
            "breath"
        } else {
            continue;
        };
        if let Some(last) = groups.last_mut()
            && last.1 == a
            && last.2 == kind
        {
            last.1 = b;
        } else {
            groups.push((a, b, kind));
        }
    }
    let mut rows = Vec::new();
    for (i, &(a, b, kind)) in groups.iter().enumerate() {
        let (confidence, reason) = match kind {
            "percussive" => (0.8, "short energy spike"),
            "unvoiced_consonant" => (0.6, "bright noise"),
            "stable_vowel" => (0.8, "sustained pitch near note centre"),
            _ => (0.4, "quiet mid-band unpitched energy"),
        };
        let mut row = span(a, b, confidence, reason);
        row["kind"] = json!(kind);
        rows.push(row);
        if kind == "stable_vowel" && b - a >= 2400 {
            // A probable syllable includes a nearby leading fricative.
            let start = match i.checked_sub(1).map(|j| groups[j]) {
                Some((s, e, "unvoiced_consonant")) if a - e <= 1440 => s,
                _ => a,
            };
            let mut syllable = span(start, b, 0.5, "voiced nucleus and possible onset");
            syllable["kind"] = json!("syllable");
            rows.push(syllable);
        }
    }
    rows
}

// Scale the step against silence on the louder channel, independently
// of the neighbouring sample outside the trim.
fn fade_frames([l, r]: Frame) -> usize {
    (l.abs().max(r.abs()) / 0.04 * WINDOW as f32).ceil() as usize
}

pub(crate) fn analyze(x: &[Frame]) -> Value {
    let blocks: Vec<_> = x.chunks(BLOCK).map(power).collect();
    let floor = (blocks.iter().copied().fold(0., f64::max) * 0.05_f64.powi(2)).max(1e-6);
    let mut hits = attacks(x, &blocks, floor);
    let mut transients: Vec<_> = hits.iter().take(64).cloned().collect();
    transients.sort_by_key(|h| h.frame);
    hits.sort_by_key(|h| h.frame);
    let runs = regions(&blocks, floor, x.len());
    let analysis = vocal_pitch::analyze(x);
    let regions = classify(x, &analysis, floor);
    let notes = analysis.notes;
    let tone: Vec<_> = notes
        .iter()
        .map(|n| {
            let mut row = span(
                n.start_frame,
                n.end_frame,
                n.confidence.into(),
                "sustained periodicity",
            );
            pitch(&mut row, n);
            row
        })
        .collect();
    let cuts: Vec<_> = cuts(x, &runs, &hits, floor)
        .into_iter()
        .map(|c| {
            let (a, b) = (c.start_frame, c.end_frame);
            let mut row = span(
                a,
                b,
                c.confidence,
                if hits.iter().any(|h| h.frame.abs_diff(a) <= WINDOW) {
                    "quiet edges around attack"
                } else {
                    "quiet activity boundaries"
                },
            );
            let pre_roll = hits
                .iter()
                .find(|h| h.frame >= a)
                .map_or(WINDOW, |h| h.frame - a);
            row["fade_in_frames"] = json!(fade_frames(x[a]).min(pre_roll));
            row["fade_out_frames"] = json!(fade_frames(x[b - 1]));
            if let Some(n) = notes.iter().find(|n| {
                b.min(n.end_frame).saturating_sub(a.max(n.start_frame)) * 5 >= (b - a) * 4
            }) {
                pitch(&mut row, n);
            }
            row
        })
        .collect();
    let loops: Vec<_> = loops(x, &runs, &hits, &blocks, floor, &notes)
        .into_iter()
        .map(|c| {
            span(
                c.start_frame,
                c.end_frame,
                c.confidence,
                "matching stereo waveform and slope",
            )
        })
        .collect();
    json!({"action":"slices","slices_version":1,"analysis_rate":48000,"analysis_frames":x.len(),
        "transients":transients,"tone":tone,"cuts":cuts,"loops":loops,"regions":regions})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_final_strike_stays_with_the_previous_hit() {
        let mut x = vec![[0.; 2]; 1700];
        x[1000..1096].fill([0.7; 2]);
        x[1480..1576].fill([0.9; 2]);
        let report = analyze(&x);
        assert_eq!(report["transients"].as_array().unwrap().len(), 2);
        let cut = &report["cuts"][0];
        assert!(cut["start_frame"].as_u64().unwrap() <= 1000);
        assert!(cut["end_frame"].as_u64().unwrap() >= 1576);

        // An unsafe ending must not cost the earlier safe cut.
        x[1576..].fill([0.1; 2]);
        let report = analyze(&x);
        let cut = &report["cuts"][0];
        assert!(cut["start_frame"].as_u64().unwrap() <= 1000);
        assert!(cut["end_frame"].as_u64().unwrap() <= 1480);
    }

    #[test]
    fn range_edge_pitch_fields_agree() {
        for hz in [65., 1100.] {
            let mut x = vec![[0.; 2]; 24000];
            for (i, frame) in x[2400..21600].iter_mut().enumerate() {
                let phase = std::f64::consts::TAU * hz * i as f64 / 48000.;
                *frame = [0.2 * phase.sin() as f32; 2];
            }
            let report = analyze(&x);
            for row in [&report["tone"][0], &report["cuts"][0]] {
                let f = row["hz"].as_f64().unwrap();
                assert!((65.0..=1100.).contains(&f) && (f - hz).abs() < hz * 0.005);
                let midi = 69. + 12. * (f / 440.).log2();
                assert!((row["midi"].as_f64().unwrap() - midi).abs() < 0.001);
                assert!(
                    (row["cents"].as_f64().unwrap() - 100. * (midi - midi.round())).abs() < 0.01
                );
            }
        }
    }

    #[test]
    fn exposed_lead_in_fade_stops_before_the_strike() {
        let mut x = vec![[0.; 2]; 4800];
        x[..960].fill([0., -0.03]);
        x[960..2400].fill([0.8; 2]);
        let report = analyze(&x);
        let cut = &report["cuts"][0];
        assert_eq!(cut["start_frame"], 959);
        assert_eq!(cut["fade_in_frames"], 1);
        assert_eq!(cut["fade_out_frames"], 0);
    }

    #[test]
    fn an_active_leading_fragment_cannot_rank_as_a_cut() {
        let mut x = vec![[0.; 2]; 4800];
        x[960..1030].fill([0.02; 2]);
        x[1032..2400].fill([0.3; 2]);
        let hits = [Attack {
            frame: 1032,
            confidence: 1.,
        }];
        let rows = cuts(&x, &[(960, 2400)], &hits, 0.000225);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].start_frame, 1031);
    }

    #[test]
    fn antiphase_hits_stay_in_their_own_cuts() {
        let mut x = vec![[0.; 2]; 18000];
        let onsets = [4799, 9731, 16017];
        for i in onsets {
            x[i] = [0.9, -0.9];
        }
        let report = analyze(&x);
        for (i, hit) in onsets.into_iter().enumerate() {
            assert_eq!(report["transients"][i]["frame"], hit);
            let cut = &report["cuts"][i];
            for key in ["midi", "cents", "hz"] {
                assert!(cut.get(key).is_none());
            }
            let a = cut["start_frame"].as_u64().unwrap() as usize;
            let b = cut["end_frame"].as_u64().unwrap() as usize;
            assert!((a..b).contains(&hit));
            assert_eq!((x[a], x[b - 1]), ([0.; 2], [0.; 2]));
        }
        assert_eq!(report["loops"], json!([]));
        assert_eq!(report["tone"], json!([]));
    }

    #[test]
    fn strikes_beyond_the_report_limit_still_guard_boundaries() {
        let mut x = vec![[0.; 2]; 960 * 70];
        for burst in x.chunks_mut(960) {
            burst[96] = [0.9; 2];
        }
        let blocks: Vec<_> = x.chunks(BLOCK).map(power).collect();
        let mut hits = attacks(&x, &blocks, 1e-6);
        assert_eq!(hits.len(), 70);
        hits.sort_by_key(|h| h.frame);
        let p = hits[69].frame;
        let rows = cuts(&x, &[(p - 240, p + 480)], &hits, 1e-6);
        assert_eq!(rows.len(), 1);
        assert!((p - BLOCK..=p).contains(&rows[0].start_frame));
    }

    #[test]
    fn region_start_never_moves_past_a_strike_into_a_quieter_pair() {
        let mut x = vec![[0.0002; 2]; 4800];
        let hit = 973;
        x[hit..hit + 240].fill([0.8; 2]);
        x[hit + 10..hit + 12].fill([0.; 2]);
        let report = analyze(&x);
        let strike = report["transients"][0]["frame"].as_u64().unwrap();
        let start = report["cuts"][0]["start_frame"].as_u64().unwrap();
        assert!(strike.abs_diff(hit as u64) <= 2 && start <= strike && strike - start <= 96);
    }

    #[test]
    fn strikes_over_a_decaying_tail_do_not_leak_into_the_previous_cut() {
        let mut x = vec![[0.; 2]; 9600];
        let onsets = [960, 3373, 5760];
        for p in onsets {
            for (i, frame) in x[p..p + 2400].iter_mut().enumerate() {
                let s = match i {
                    20..=21 => 0., // tempting but late quiet pair
                    0..=95 => 0.5,
                    _ => 0.08 - 0.05 * i as f32 / 2400.,
                };
                *frame = [s; 2];
            }
        }
        let report = analyze(&x);
        let mut cuts = report["cuts"].as_array().unwrap().clone();
        cuts.sort_by_key(|c| c["start_frame"].as_u64().unwrap());
        assert_eq!(cuts.len(), onsets.len(), "{report}");
        for (i, p) in onsets.into_iter().enumerate() {
            assert_eq!(report["transients"][i]["frame"], p);
            let start = cuts[i]["start_frame"].as_u64().unwrap() as usize;
            assert!(start <= p && p - start <= BLOCK);
            if i > 0 {
                assert_eq!(cuts[i - 1]["end_frame"], start);
                assert!(x[start - BLOCK..start].iter().all(|s| s[0] < 0.032));
            }
        }

        // No safe pre-strike pair on the right: veto both adjacent cuts
        // rather than falling forward to the quiet pair inside the strike.
        let p = onsets[1];
        for frame in &mut x[p - BLOCK - 1..p] {
            frame[1] = 0.06;
        }
        let report = analyze(&x);
        assert_eq!(report["transients"][1]["frame"], p);
        assert_eq!(report["cuts"].as_array().unwrap().len(), 1);
        assert!(report["cuts"][0]["start_frame"].as_u64().unwrap() > p as u64);
    }

    #[test]
    fn signed_bass_turn_and_one_bad_channel_veto_a_loop() {
        let mut x: Vec<_> = (0..14400)
            .map(|i| {
                let s = (std::f32::consts::TAU * (i % 600) as f32 / 600.).sin();
                [s, -s]
            })
            .collect();
        let (a, b) = (600, 10200);
        assert!(seam(&x, a, b, 1e-6).unwrap() > 0.5);
        assert!(seam(&x, a, b + 2, 1e-6).is_none());
        let report = analyze(&x);
        let loops = report["loops"].as_array().unwrap();
        assert!(!loops.is_empty());
        for row in loops {
            let start = row["start_frame"].as_u64().unwrap() as usize;
            let end = row["end_frame"].as_u64().unwrap() as usize;
            assert_eq!((end - start) % 600, 0);
            assert!((x[start][0] - x[end - 1][0]).abs() < 0.011);
        }
        for i in [b - 1, b] {
            let original = x[i][1];
            x[i][1] += 0.45;
            assert!(seam(&x, a, b, 1e-6).is_none());
            x[i][1] = original;
        }
    }

    #[test]
    fn dc_does_not_mask_a_kink_and_silent_side_does_not_veto() {
        let mut x: Vec<_> = (0..MIN_LOOP + 481)
            .map(|i| {
                let phase = std::f32::consts::TAU * (i % 240) as f32 / 240.;
                [0.3 + 0.01 * phase.sin(), 0.]
            })
            .collect();
        let report = analyze(&x);
        assert_eq!(report["loops"].as_array().unwrap().len(), 1);
        let end = 240 + MIN_LOOP;
        assert!(seam(&x, 240, end, 1e-6).is_some());
        for frame in &mut x[end - WINDOW..] {
            frame[0] += 0.0006;
        }
        assert!(seam(&x, 240, end, 1e-6).is_none());
    }

    #[test]
    fn no_safe_edges_on_a_dc_step() {
        let mut x = vec![[0.8, -0.8]; 12000];
        x[6000..].fill([-0.8, 0.8]);
        let report = analyze(&x);
        assert_eq!(report["cuts"], json!([]));
        assert_eq!(report["loops"], json!([]));
    }
}
