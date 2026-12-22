//! Times in seconds against one score's beat grid. One request object serves
//! `fit JSON` (propose tempos), `fit FILE JSON` (check a score) and `deliver`
//! (write the file), so the object that passed a check is the one delivered.
//! A score is placed with its own clock, so a tempo map moves its grid lines
//! and note starts; `fit JSON` only proposes one constant tempo and reads no
//! project. Nothing here knows what the audio is for: markers are ids and times.
use crate::model::{Layer, Object, Project, objects, present};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod cues;
pub(crate) use cues::{MAX_REQUEST as MAX_CUES_REQUEST, catalog as cues_catalog, cues, sheet};

pub(crate) const RATE: f64 = 48_000.;
pub(crate) const MAX_REQUEST: usize = 64 << 10;
/// The longest delivery: 1.6 times the longest print (360 s score + 4 s tail).
pub(crate) const MAX_SECONDS: f64 = 600.;
pub(crate) const MAX_MARKERS: usize = 256;
const MAX_ID: usize = 64;
pub(crate) const MARKER_PATTERN: &str = "^[A-Za-z0-9_.-]{1,64}$";
pub(crate) const LANDS: [&str; 2] = ["grid", "note"];
pub(crate) const TOLERANCE_MS: [f64; 2] = [0.1, 1000.];
pub(crate) const DEFAULT_TOLERANCE_MS: f64 = 10.;
pub(crate) const MAX_SUBDIVISION: u32 = 4;
pub(crate) const MAX_BEATS_PER_BAR: u32 = 16;
pub(crate) const BPM_SEARCH: [f64; 2] = [30., 300.];
pub(crate) const DEFAULT_BPM_SEARCH: [f64; 2] = [60., 180.];
pub(crate) const MAX_COUNT: usize = 20;
pub(crate) const DEFAULT_COUNT: usize = 5;
pub(crate) const TARGET_LUFS: [f64; 2] = [-70., 0.];
pub(crate) const CEILING_DBFS: [f64; 2] = [-60., 0.];

/// Frames per beat, exactly as the renderer computes it.
pub(crate) fn frames_per_beat(bpm: f64) -> f64 {
    60. * RATE / bpm
}

/// The frame the renderer starts a note at: `round(beat × frames per beat)`,
/// halves away from zero. The same expression as `audio::layer_audio`.
pub(crate) fn frame(beat: f64, fpb: f64) -> usize {
    (beat * fpb).round() as usize
}

/// A time in seconds as a frame: `round(seconds × 48000)`, halves away from zero.
pub(crate) fn seconds_to_frame(seconds: f64) -> usize {
    (seconds * RATE).round() as usize
}

pub(crate) fn frame_seconds(frame: usize) -> f64 {
    frame as f64 / RATE
}

/// What a marker must land on in `fit FILE JSON`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Land {
    /// A grid line of the score's tempo (whole beats, or the subdivision).
    #[default]
    Grid,
    /// The start of an audible note, on any layer.
    Note,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Marker {
    pub id: String,
    /// Seconds from the start of the delivery.
    pub at: f64,
    #[serde(default, deserialize_with = "present")]
    pub land: Option<Land>,
}

fn ten() -> f64 {
    DEFAULT_TOLERANCE_MS
}
fn one() -> u32 {
    1
}
fn four() -> u32 {
    4
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    /// Target length in seconds.
    pub seconds: f64,
    #[serde(default, deserialize_with = "objects")]
    pub markers: Vec<Marker>,
    #[serde(default = "ten")]
    pub tolerance_ms: f64,
    /// Grid lines per beat: 1 whole beats, 2 halves, 3 thirds, 4 quarters.
    #[serde(default = "one")]
    pub subdivision: u32,
    #[serde(default = "four")]
    pub beats_per_bar: u32,
    /// The default for markers without their own `land`.
    #[serde(default)]
    pub land: Land,
    // `fit JSON` only: the tempo search.
    #[serde(default, deserialize_with = "present")]
    bpm_min: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    bpm_max: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    bpm_step: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    count: Option<usize>,
    // `fit FILE JSON` and `deliver`: the finished file.
    #[serde(default, deserialize_with = "present")]
    fade_seconds: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    pub target_lufs: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    pub gain: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    ceiling_dbfs: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    ceiling_dbtp: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    pub limiter: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    loudest: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    pub overwrite: Option<bool>,
}

/// Which command reads the request: each refuses fields it cannot use.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Use {
    Fit,
    Check,
    Deliver,
}

impl Use {
    fn name(self) -> &'static str {
        match self {
            Use::Fit => "fit",
            Use::Check => "fit",
            Use::Deliver => "deliver",
        }
    }
}

pub(crate) const DEFAULT_FADE: f64 = 1.;
pub(crate) const DEFAULT_CEILING: f64 = -1.;
pub(crate) const BPM_STEPS: [f64; 4] = [1., 0.5, 0.1, 0.01];

impl Request {
    pub(crate) fn parse(input: &str, usage: Use) -> Result<Self, String> {
        let name = usage.name();
        if input.len() > MAX_REQUEST {
            return Err(format!("{name} request exceeds 64 KiB"));
        }
        let schema = match usage {
            Use::Fit => "fit",
            Use::Check => "fit_file",
            Use::Deliver => "deliver",
        };
        let Object(req) = serde_json::from_str::<Object<Self>>(input).map_err(|e| {
            format!(
                "invalid {name} request: {}",
                crate::schema::explain(schema, input, &e)
            )
        })?;
        req.check(usage)
            .map_err(|e| format!("invalid {name} request: {e}"))?;
        Ok(req)
    }

    fn check(&self, usage: Use) -> Result<(), String> {
        if self.overwrite.is_some() && usage != Use::Deliver {
            return Err("overwrite is only for deliver".into());
        }
        if !(self.seconds.is_finite() && self.seconds > 0. && self.seconds <= MAX_SECONDS) {
            return Err(format!(
                "seconds must be a length above 0 and at most {MAX_SECONDS}, got {}",
                self.seconds
            ));
        }
        if self.frames() == 0 {
            return Err("seconds is shorter than one frame (1/48000 s)".into());
        }
        if self.markers.len() > MAX_MARKERS {
            return Err(format!(
                "markers: at most {MAX_MARKERS} markers, got {}",
                self.markers.len()
            ));
        }
        let mut ids = BTreeSet::new();
        for (i, m) in self.markers.iter().enumerate() {
            let ok = !m.id.is_empty()
                && m.id.len() <= MAX_ID
                && m.id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
            if !ok {
                return Err(format!(
                    "markers[{i}].id: marker id {:?} must be 1-{MAX_ID} letters, digits, '_', '.' or '-' ({MARKER_PATTERN})",
                    crate::model::clip(&m.id)
                ));
            }
            if !ids.insert(m.id.as_str()) {
                return Err(format!(
                    "markers[{i}].id: marker id {:?} is used twice",
                    m.id
                ));
            }
            if !(m.at.is_finite() && 0. <= m.at && m.at <= self.seconds) {
                return Err(format!(
                    "markers[{i}].at: marker {} at {} s is outside 0..={} s (the target length)",
                    m.id, m.at, self.seconds
                ));
            }
        }
        let [low, high] = TOLERANCE_MS;
        if !(self.tolerance_ms.is_finite() && (low..=high).contains(&self.tolerance_ms)) {
            return Err(format!(
                "tolerance_ms must be in {low}..={high}, got {}",
                self.tolerance_ms
            ));
        }
        if !(1..=MAX_SUBDIVISION).contains(&self.subdivision) {
            return Err(format!(
                "subdivision must be 1 (beats), 2 (halves), 3 (thirds) or 4 (quarters): in 1..={MAX_SUBDIVISION}, got {}",
                self.subdivision
            ));
        }
        if !(1..=MAX_BEATS_PER_BAR).contains(&self.beats_per_bar) {
            return Err(format!(
                "beats_per_bar must be in 1..={MAX_BEATS_PER_BAR}, got {}",
                self.beats_per_bar
            ));
        }
        let search = self.bpm_min.is_some()
            || self.bpm_max.is_some()
            || self.bpm_step.is_some()
            || self.count.is_some();
        let finish = self.fade_seconds.is_some()
            || self.gain.is_some()
            || self.ceiling_dbtp.is_some()
            || self.limiter.is_some()
            || self.target_lufs.is_some()
            || self.ceiling_dbfs.is_some();
        match usage {
            Use::Fit if self.loudest.is_some() => {
                return Err("loudest needs a score: use fit FILE JSON or deliver".into());
            }
            Use::Fit if finish => {
                return Err("fade_seconds, gain, limiter, target_lufs, ceiling_dbtp and ceiling_dbfs need a score: \
                     use fit FILE JSON or deliver"
                    .into());
            }
            Use::Fit => {
                let (min, max) = self.bpm_range();
                let [low, high] = BPM_SEARCH;
                for (name, v) in [("bpm_min", min), ("bpm_max", max)] {
                    if !(v.is_finite() && (low..=high).contains(&v)) {
                        return Err(format!("{name} must be in {low}..={high}, got {v}"));
                    }
                }
                if min > max {
                    return Err(format!(
                        "bpm_min must not exceed bpm_max, got bpm_min {min} and bpm_max {max}"
                    ));
                }
                if !BPM_STEPS.contains(&self.step()) {
                    return Err(format!(
                        "bpm_step must be 1, 0.5, 0.1 or 0.01, got {}",
                        self.step()
                    ));
                }
                if !(1..=MAX_COUNT).contains(&self.count()) {
                    return Err(format!(
                        "count must be in 1..={MAX_COUNT}, got {}",
                        self.count()
                    ));
                }
            }
            Use::Check | Use::Deliver if search => {
                return Err("bpm_min, bpm_max, bpm_step and count are for fit JSON; \
                     a score has its own tempo"
                    .into());
            }
            Use::Check | Use::Deliver => {
                // Only an explicit fade: the default shortens itself to fit.
                if let Some(fade) = self.fade_seconds
                    && !(fade.is_finite() && 0. <= fade && fade <= self.seconds)
                {
                    return Err(format!(
                        "fade_seconds must be in 0..={} (the target length), got {fade}",
                        self.seconds
                    ));
                }
                let [low, high] = TARGET_LUFS;
                if self.loudest() {
                    if self.gain.is_some() {
                        return Err("loudest sets the gain itself: choose loudest or gain".into());
                    }
                    if self.limiter == Some(true) && self.target_lufs.is_none() {
                        return Err("loudest with limiter needs a loudness to stop at: \
                             add target_lufs or remove limiter"
                            .into());
                    }
                }
                if let Some(gain) = self.gain {
                    if !(gain.is_finite() && gain > 0.) {
                        return Err("gain must be a finite positive linear factor".into());
                    }
                    if self.target_lufs.is_some() {
                        return Err("choose gain or target_lufs, not both".into());
                    }
                }
                if let Some(t) = self.target_lufs
                    && !(t.is_finite() && (low..=high).contains(&t))
                {
                    return Err(format!("target_lufs must be in {low}..={high}, got {t}"));
                }
                let [low, high] = CEILING_DBFS;
                if let Some(c) = self.ceiling_dbtp
                    && !(c.is_finite() && (low..=high).contains(&c))
                {
                    return Err(format!("ceiling_dbtp must be in {low}..={high}, got {c}"));
                }
                if let Some(c) = self.ceiling_dbfs
                    && !(c.is_finite() && (low..=high).contains(&c))
                {
                    return Err(format!("ceiling_dbfs must be in {low}..={high}, got {c}"));
                }
            }
        }
        Ok(())
    }

    /// The delivery length: `round(seconds × 48000)` frames.
    pub(crate) fn frames(&self) -> usize {
        seconds_to_frame(self.seconds)
    }
    fn bpm_range(&self) -> (f64, f64) {
        (
            self.bpm_min.unwrap_or(DEFAULT_BPM_SEARCH[0]),
            self.bpm_max.unwrap_or(DEFAULT_BPM_SEARCH[1]),
        )
    }
    fn step(&self) -> f64 {
        self.bpm_step.unwrap_or(BPM_STEPS[0])
    }
    fn count(&self) -> usize {
        self.count.unwrap_or(DEFAULT_COUNT)
    }
    /// As given, else the default 1 s, or the whole file if it is shorter.
    pub(crate) fn fade(&self) -> f64 {
        self.fade_seconds.unwrap_or(DEFAULT_FADE.min(self.seconds))
    }
    pub(crate) fn true_ceiling(&self) -> f64 {
        self.ceiling_dbtp.unwrap_or(DEFAULT_CEILING)
    }
    pub(crate) fn loudest(&self) -> bool {
        self.loudest == Some(true)
    }
    /// The independent sample-peak ceiling, defaulting only when delivery
    /// chooses the gain: with a target or `loudest`.
    pub(crate) fn ceiling(&self) -> Option<f64> {
        self.ceiling_dbfs
            .or((self.target_lufs.is_some() || self.loudest()).then_some(DEFAULT_CEILING))
    }
    fn land(&self, m: &Marker) -> Land {
        m.land.unwrap_or(self.land)
    }
}

/// One tempo's beat grid, with the bar length used to name positions. A
/// constant grid (every `fit JSON` proposal, and a score whose tempo never
/// changes) uses `bpm` and `fpb` directly; a mapped score carries its clock.
#[derive(Clone, Copy)]
pub(crate) struct Grid<'a> {
    /// The constant tempo, or the mapped score's base tempo.
    pub bpm: f64,
    /// Frames per beat at that base tempo.
    pub fpb: f64,
    clock: Option<crate::tempo::Clock<'a>>,
    pub subdivision: u32,
    pub beats_per_bar: u32,
}

/// Where a time lands on a grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
    /// Grid lines from the start: the score beat is `step / subdivision`.
    pub step: u64,
    pub frame: usize,
    /// Grid line minus marker, in whole frames.
    pub offset: i64,
}

/// Frames from the marker's frame to where it lands. Errors are whole frames,
/// so in milliseconds they are multiples of 1/48 ms, and the verdict is exact.
fn offset(frame: usize, at: f64) -> i64 {
    frame as i64 - seconds_to_frame(at) as i64
}

/// An offset in milliseconds: positive when the landing comes after the marker.
fn ms(offset: i64) -> f64 {
    offset as f64 * 1000. / RATE
}

/// Within the tolerance: `|offset| <= tolerance_ms × 48` frames, decided on
/// whole frames so floating-point noise cannot move a marker in or out.
fn within(offset: i64, tolerance_ms: f64) -> bool {
    offset.unsigned_abs() as f64 <= tolerance_ms * RATE / 1000.
}

impl Placement {
    pub(crate) fn error_ms(&self) -> f64 {
        ms(self.offset)
    }
}

impl<'a> Grid<'a> {
    /// A constant grid at one tempo, with the renderer's frames per beat.
    pub(crate) fn new(bpm: f64, subdivision: u32, beats_per_bar: u32) -> Self {
        Self {
            bpm,
            fpb: frames_per_beat(bpm),
            clock: None,
            subdivision,
            beats_per_bar,
        }
    }

    /// A score's grid: its clock when the tempo map varies, else the constant
    /// formula exactly as `fit JSON` proposes it. `bpm` and `fpb` stay the
    /// base rate either way.
    pub(crate) fn for_score(project: &'a Project, subdivision: u32, beats_per_bar: u32) -> Self {
        let clock = project.clock();
        if clock.variable() {
            Self {
                clock: Some(clock),
                ..Self::new(project.bpm, subdivision, beats_per_bar)
            }
        } else {
            Self::new(project.bpm, subdivision, beats_per_bar)
        }
    }

    /// Whether positions come from a varying tempo map.
    pub(crate) fn variable(&self) -> bool {
        self.clock.is_some()
    }

    /// The frame the renderer starts a note on `beat`: the constant formula,
    /// or the score's clock (`round(frames(beat))`) when the tempo varies.
    pub(crate) fn frame(&self, beat: f64) -> usize {
        match self.clock {
            Some(clock) => clock.frame(beat),
            None => frame(beat, self.fpb),
        }
    }

    pub(crate) fn beat(&self, step: u64) -> f64 {
        step as f64 / f64::from(self.subdivision)
    }

    /// The grid line nearest `at` seconds, comparing the frame the renderer
    /// would start a note on it with the marker's frame (`round(at × 48000)`,
    /// as `deliver` counts). A constant grid estimates the line from the
    /// marker's time; a tempo map from its beat at the marker's frame. Ties
    /// go to the earlier line.
    pub(crate) fn place(&self, at: f64) -> Placement {
        let sub = f64::from(self.subdivision);
        let guess = match self.clock {
            None => (at * self.bpm / 60. * sub).round() as u64,
            Some(clock) => (clock.beat(seconds_to_frame(at) as f64) * sub).round() as u64,
        };
        let mut best: Option<Placement> = None;
        for step in guess.saturating_sub(1)..=guess + 1 {
            let frame = self.frame(self.beat(step));
            let offset = offset(frame, at);
            if best.is_none_or(|b| offset.unsigned_abs() < b.offset.unsigned_abs()) {
                best = Some(Placement {
                    step,
                    frame,
                    offset,
                });
            }
        }
        best.unwrap()
    }

    /// One-based bar and one-based beat within it, for a zero-based score beat.
    pub(crate) fn bar_beat(&self, beat: f64) -> (u64, f64) {
        let per = f64::from(self.beats_per_bar);
        let bar = (beat / per).floor();
        (bar as u64 + 1, beat - bar * per + 1.)
    }

    fn describe(&self, p: Placement) -> Value {
        let beat = self.beat(p.step);
        let (bar, in_bar) = self.bar_beat(beat);
        json!({"score_beat": beat, "bar": bar, "beat": in_bar, "frame": p.frame,
               "seconds": frame_seconds(p.frame), "error_ms": p.error_ms(),
               "error_frames": p.offset})
    }

    /// Whole bars whose last barline is at or before `target` frames, at least
    /// one, and within the longest score PHYZOME accepts (`6 × bpm` beats).
    fn bars(&self, target: usize) -> u64 {
        let per = f64::from(self.beats_per_bar);
        let barline = |n: u64| frame(n as f64 * per, self.fpb);
        let limit = (crate::model::most_beats(self.bpm) / per).floor() as u64;
        let mut n = (target as f64 / (per * self.fpb)).floor() as u64;
        while n > 0 && barline(n) > target {
            n -= 1;
        }
        while barline(n + 1) <= target {
            n += 1;
        }
        n.min(limit).max(1)
    }
}

/// A tempo's summary in the search, before the details are built.
struct Scored {
    hundredths: u64,
    steps: Vec<u64>,
    misses: usize,
    /// Worst and total |offset|, in frames.
    worst: u64,
    total: u64,
    bars: u64,
    ending: usize,
}

/// How plain a tempo is: 0 whole BPM, 1 half, 2 tenth, 3 hundredth.
fn plainness(hundredths: u64) -> u8 {
    match hundredths {
        h if h % 100 == 0 => 0,
        h if h % 50 == 0 => 1,
        h if h % 10 == 0 => 2,
        _ => 3,
    }
}

/// `fit JSON`: tempos and bar grids that put the markers on grid lines.
pub(crate) fn fit(input: &str) -> Result<Value, String> {
    let req = Request::parse(input, Use::Fit)?;
    let target = req.frames();
    let (min, max) = req.bpm_range();
    // Whole hundredths of a BPM, so every tempo is exactly a decimal value.
    let step = (req.step() * 100.).round() as u64;
    let low = ((min * 100. - 1e-6).ceil() as u64).div_ceil(step) * step;
    let high = ((max * 100. + 1e-6).floor() as u64) / step * step;
    if low > high {
        return Err(format!(
            "no tempo on a {} BPM step lies in {min}..={max}",
            req.step()
        ));
    }
    let mut scored = vec![];
    for hundredths in (low..=high).step_by(step as usize) {
        let grid = Grid::new(hundredths as f64 / 100., req.subdivision, req.beats_per_bar);
        let mut s = Scored {
            hundredths,
            steps: Vec::with_capacity(req.markers.len()),
            misses: 0,
            worst: 0,
            total: 0,
            bars: grid.bars(target),
            ending: 0,
        };
        let score_frames = frame(s.bars as f64 * f64::from(req.beats_per_bar), grid.fpb);
        s.ending = target.abs_diff(score_frames);
        for m in &req.markers {
            let p = grid.place(m.at);
            s.steps.push(p.step);
            s.misses += usize::from(
                unreachable(p.frame, score_frames, target).is_some()
                    || !within(p.offset, req.tolerance_ms),
            );
            s.worst = s.worst.max(p.offset.unsigned_abs());
            s.total += p.offset.unsigned_abs();
        }
        scored.push(s);
    }
    // Fewest misses, then the smallest worst error, then the smallest total
    // error, then the plainer tempo, then the final barline nearest the end,
    // then the slower tempo.
    scored.sort_by(|a, b| {
        a.misses
            .cmp(&b.misses)
            .then(a.worst.cmp(&b.worst))
            .then(a.total.cmp(&b.total))
            .then(plainness(a.hundredths).cmp(&plainness(b.hundredths)))
            .then(a.ending.cmp(&b.ending))
            .then(a.hundredths.cmp(&b.hundredths))
    });
    // One candidate per distinct grid: the same grid lines for every marker
    // and the same number of bars at another tempo is the same notation.
    let mut seen = BTreeSet::new();
    let tempos = scored.len();
    let mut candidates = vec![];
    for s in scored {
        if candidates.len() == req.count() {
            break;
        }
        if !seen.insert((s.steps.clone(), s.bars)) {
            continue;
        }
        candidates.push(candidate(&req, &s, candidates.len() + 1, target));
    }
    Ok(json!({
        "ok": true,
        "command": "fit",
        "seconds": req.seconds,
        "frames": target,
        "tolerance_ms": req.tolerance_ms,
        "subdivision": req.subdivision,
        "beats_per_bar": req.beats_per_bar,
        "searched": {"bpm_min": min, "bpm_max": max, "bpm_step": req.step(), "tempos": tempos},
        "all_land": candidates.first().is_some_and(|c| c["misses"].as_array().is_some_and(Vec::is_empty)),
        "candidates": candidates,
    }))
}

fn candidate(req: &Request, s: &Scored, rank: usize, target: usize) -> Value {
    let grid = Grid::new(
        s.hundredths as f64 / 100.,
        req.subdivision,
        req.beats_per_bar,
    );
    let beats = s.bars as f64 * f64::from(req.beats_per_bar);
    let score = frame(beats, grid.fpb);
    let print = score + 4 * RATE as usize;
    let mut misses = vec![];
    let markers: Vec<Value> = req
        .markers
        .iter()
        .map(|m| {
            let p = grid.place(m.at);
            let close = within(p.offset, req.tolerance_ms);
            let reason = unreachable(p.frame, score, target);
            if !close || reason.is_some() {
                misses.push(m.id.as_str());
            }
            let mut v = grid.describe(p);
            v["id"] = json!(m.id);
            v["at"] = json!(m.at);
            v["within"] = json!(close);
            v["in_score"] = json!(p.frame < score);
            v["in_print"] = json!(p.frame < print);
            v["lands"] = json!(close && reason.is_none());
            v["reason"] = json!(reason);
            v
        })
        .collect();
    json!({
        "rank": rank,
        "bpm": grid.bpm,
        "frames_per_beat": grid.fpb,
        "beats_per_bar": req.beats_per_bar,
        "bars": s.bars,
        "score_beats": beats,
        "score_frames": score,
        "score_seconds": frame_seconds(score),
        "ending_seconds": (target as f64 - score as f64) / RATE,
        "print_seconds": frame_seconds(print),
        "print_covers_target": print >= target,
        "worst_error_ms": ms(s.worst as i64),
        "misses": misses,
        "markers": markers,
    })
}

/// Why no note can sound at `frame`, if none can: a note starts before the
/// final barline (`score` frames), and its first sample is the next frame,
/// which must be inside the file (`target` frames).
fn unreachable(frame: usize, score: usize, target: usize) -> Option<&'static str> {
    if frame >= score {
        Some("on or after the final barline: no note can start there")
    } else if frame + 1 >= target {
        Some("after the end of the file: a note there would not sound in it")
    } else {
        None
    }
}

/// Whether the layer is heard: the renderer's own test.
fn audible(project: &Project, layer: &Layer, fpb: f64) -> bool {
    !crate::audio::unheard(project, layer, fpb)
}

/// Note starts of the audible layers, sorted by frame, then score order.
/// A note start: (frame, layer index, note index).
type Start = (usize, usize, usize);

fn starts(project: &Project, grid: &Grid<'_>) -> Vec<Start> {
    let mut all = vec![];
    for (l, layer) in project.layers.iter().enumerate() {
        // `silent` only needs a positive rate to see whether a gain lane is active.
        if audible(project, layer, grid.fpb) {
            for (i, note) in layer.notes.iter().enumerate() {
                all.push((grid.frame(note.beat), l, i));
            }
        }
    }
    all.sort_unstable();
    all
}

/// `fit FILE JSON`'s marker checks against the score's grid and note starts,
/// both on the score's own clock (its tempo map when that varies).
pub(crate) fn marker_checks(req: &Request, project: &Project) -> Vec<Value> {
    let grid = Grid::for_score(project, req.subdivision, req.beats_per_bar);
    let starts = starts(project, &grid);
    let score = grid.frame(project.beats);
    let target = req.frames();
    req.markers
        .iter()
        .map(|m| {
            let land = req.land(m);
            let g = grid.place(m.at);
            // The nearest note start: the first at or after the marker's
            // frame, or the last before it. Ties go to the earlier start.
            let at = seconds_to_frame(m.at);
            let i = starts.partition_point(|s| s.0 < at);
            let nearest = [i.checked_sub(1), Some(i)]
                .into_iter()
                .flatten()
                .filter_map(|i| starts.get(i))
                .min_by_key(|s| offset(s.0, m.at).unsigned_abs());
            let note = nearest.map(|s| {
                let layer = &project.layers[s.1];
                let n = layer.notes[s.2];
                let d = offset(s.0, m.at);
                json!({"layer": layer.id, "index": s.2, "key": n.key, "vel": n.vel,
                       "beat": n.beat, "len": n.len, "frame": s.0,
                       "seconds": frame_seconds(s.0), "error_ms": ms(d), "error_frames": d})
            });
            // Every audible layer that starts a note within the tolerance of
            // the marker, in score order: one quiet note can land a marker,
            // so say what else happens there.
            let reach = (req.tolerance_ms * RATE / 1000.).floor() as usize;
            let from = starts.partition_point(|s| s.0 + reach < at);
            // (layer index, its note starts here), in the order first met.
            let mut at_marker: Vec<(usize, Vec<&Start>)> = vec![];
            for s in starts[from..].iter().take_while(|s| s.0 <= at + reach) {
                if !within(offset(s.0, m.at), req.tolerance_ms) {
                    continue;
                }
                match at_marker.iter_mut().find(|(l, _)| *l == s.1) {
                    Some((_, notes)) => notes.push(s),
                    None => at_marker.push((s.1, vec![s])),
                }
            }
            at_marker.sort_by_key(|(l, _)| *l);
            let layers_at_marker: Vec<Value> = at_marker
                .iter()
                .map(|(l, notes)| {
                    let layer = &project.layers[*l];
                    let first = notes
                        .iter()
                        .min_by_key(|s| offset(s.0, m.at).unsigned_abs())
                        .expect("a layer here has a note");
                    let d = offset(first.0, m.at);
                    json!({"layer": layer.id, "voice": layer.voice, "gain": layer.gain,
                           "notes": notes.len(),
                           "keys": notes.iter().map(|s| layer.notes[s.2].key).collect::<Vec<_>>(),
                           "max_vel": notes.iter().map(|s| layer.notes[s.2].vel).max(),
                           "error_ms": ms(d), "error_frames": d})
                })
                .collect();
            let landing = match land {
                Land::Grid => Some((g.frame, g.offset)),
                Land::Note => nearest.map(|s| (s.0, offset(s.0, m.at))),
            };
            let reason = match landing {
                None => Some("no audible note in the score"),
                Some((f, _)) => unreachable(f, score, target),
            };
            let pass =
                reason.is_none() && landing.is_some_and(|(_, d)| within(d, req.tolerance_ms));
            json!({"check": "marker", "id": m.id, "at": m.at, "land": land, "pass": pass,
                   "error_ms": landing.map(|(_, d)| ms(d)),
                   "error_frames": landing.map(|(_, d)| d),
                   "tolerance_ms": req.tolerance_ms, "reason": reason,
                   "grid": grid.describe(g), "note": note,
                   "layers_at_marker": layers_at_marker})
        })
        .collect()
}

/// For the `musician` discovery output.
pub(crate) fn catalog() -> Value {
    json!({
        "fit": {
            "usage": ["fit JSON", "fit FILE JSON"],
            "request": "seconds (target length); markers [{id, at (seconds), land?}]; tolerance_ms (default 10; errors are whole frames, within when |frames| <= tolerance_ms x 48); subdivision 1|2|3|4 grid lines per beat (default 1); beats_per_bar 1..16 (default 4); land grid|note (default grid)",
            "fit_json": "proposes tempos; also bpm_min, bpm_max (default 60..180), bpm_step 1|0.5|0.1|0.01 (default 1), count 1..20 (default 5). A marker lands when within the tolerance and before the final barline; others are named in misses with a reason. Reads no project",
            "fit_file": "checks a score: length, every marker (grid or note start, before the final barline and inside the file) and the loudness of the delivery deliver would write; also fade_seconds, target_lufs or gain, loudest, limiter, ceiling_dbtp and ceiling_dbfs as for deliver. A failed check is exit 0 with pass:false",
            "ranking": "fewest misses, smallest worst error, smallest total error, plainer tempo, final barline nearest the end, slower; one candidate per distinct grid",
            "example": {"seconds": 30, "markers": [{"id": "a", "at": 4.2}, {"id": "b", "at": 9.5}], "tolerance_ms": 10, "subdivision": 2}
        },
        "cues": cues_catalog(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str, usage: Use) -> Result<Request, String> {
        Request::parse(json, usage)
    }

    #[test]
    fn frame_arithmetic_is_the_renderers() {
        for bpm in [77.7, 113., 133.33, 61.123456789, 299.9, 120.] {
            let fpb = frames_per_beat(bpm);
            let mut p = crate::testing::ensemble();
            p.bpm = bpm;
            p.beats = 16.;
            // `audio::grid` is the renderer's frames per beat.
            assert_eq!(crate::audio::frames_per_beat(&p), fpb);
            for beat in [0., 0.3333, 1.7777, 2.5, 15.9999] {
                assert_eq!(frame(beat, fpb), (beat * fpb).round() as usize);
            }
        }
        assert_eq!(seconds_to_frame(30.), 1_440_000);
        assert_eq!(seconds_to_frame(0.5 / RATE), 1);
        assert_eq!(seconds_to_frame(0.49 / RATE), 0);
    }

    #[test]
    fn placement_picks_the_nearest_grid_line_on_frames() {
        let g = Grid::new(120., 1, 4);
        let p = g.place(4.2);
        assert_eq!((p.step, p.frame, p.offset), (8, 192_000, -9600));
        assert_eq!(p.error_ms(), -200.);
        let p = g.place(4.3);
        assert_eq!((p.step, p.offset), (9, 9600));
        assert_eq!(p.error_ms(), 200.);
        // Halves.
        let g = Grid::new(120., 2, 4);
        assert_eq!(g.place(4.25).step, 17);
        assert_eq!(g.place(0.).step, 0);
        assert_eq!(g.bar_beat(8.5), (3, 1.5));
        assert_eq!(g.bar_beat(0.), (1, 1.));
        assert_eq!(g.bar_beat(3.), (1, 4.));
    }

    #[test]
    fn bars_end_at_or_before_the_target() {
        let g = Grid::new(120., 1, 4);
        assert_eq!(g.bars(1_440_000), 15); // 30 s exactly
        assert_eq!(g.bars(1_439_999), 14);
        assert_eq!(g.bars(1), 1); // never zero bars
        // Never more than the 360 s a score may last.
        assert_eq!(g.bars(600 * 48_000), 180);
        let g = Grid::new(113.7, 1, 3);
        let n = g.bars(1_440_000);
        assert!(frame(n as f64 * 3., g.fpb) <= 1_440_000);
        assert!(frame((n + 1) as f64 * 3., g.fpb) > 1_440_000);
    }

    #[test]
    fn requests_are_strict() {
        for (json, usage, why) in [
            (r#"{}"#, Use::Fit, "missing field `seconds`"),
            (r#"{"seconds":0}"#, Use::Fit, "above 0"),
            (r#"{"seconds":-1}"#, Use::Deliver, "above 0"),
            (r#"{"seconds":600.1}"#, Use::Deliver, "at most 600"),
            (
                r#"{"seconds":1e-6}"#,
                Use::Deliver,
                "shorter than one frame",
            ),
            (r#"{"seconds":1e999}"#, Use::Fit, "invalid fit request"),
            (r#"{"seconds":null}"#, Use::Fit, "invalid fit request"),
            (r#"{"seconds":"30"}"#, Use::Fit, "invalid fit request"),
            (r#"{"seconds":30,"tempo":120}"#, Use::Fit, "unknown field"),
            (
                r#"{"seconds":30,"markers":null}"#,
                Use::Fit,
                "invalid fit request",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"a","at":1},{"id":"a","at":2}]}"#,
                Use::Fit,
                "used twice",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"a","at":30.001}]}"#,
                Use::Fit,
                "outside",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"a","at":-0.001}]}"#,
                Use::Fit,
                "outside",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"","at":1}]}"#,
                Use::Fit,
                "marker id",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"a b","at":1}]}"#,
                Use::Fit,
                "marker id",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"a","at":1,"land":"beat"}]}"#,
                Use::Fit,
                "unknown variant",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"a","at":1,"land":null}]}"#,
                Use::Fit,
                "invalid fit request",
            ),
            (
                r#"{"seconds":30,"markers":[{"id":"a"}]}"#,
                Use::Fit,
                "missing field `at`",
            ),
            (
                r#"{"seconds":30,"markers":[[ "a", 1 ]]}"#,
                Use::Fit,
                "invalid fit request",
            ),
            (
                r#"{"seconds":30,"tolerance_ms":0}"#,
                Use::Fit,
                "tolerance_ms",
            ),
            (r#"{"seconds":30,"subdivision":8}"#, Use::Fit, "subdivision"),
            (
                r#"{"seconds":30,"beats_per_bar":0}"#,
                Use::Fit,
                "beats_per_bar",
            ),
            (r#"{"seconds":30,"bpm_min":20}"#, Use::Fit, "bpm_min"),
            (
                r#"{"seconds":30,"bpm_min":150,"bpm_max":100}"#,
                Use::Fit,
                "must not exceed",
            ),
            (r#"{"seconds":30,"bpm_step":0.25}"#, Use::Fit, "bpm_step"),
            (r#"{"seconds":30,"count":0}"#, Use::Fit, "count"),
            (
                r#"{"seconds":30,"target_lufs":-16}"#,
                Use::Fit,
                "need a score",
            ),
            (r#"{"seconds":30,"bpm_min":90}"#, Use::Check, "for fit JSON"),
            (r#"{"seconds":30,"count":3}"#, Use::Deliver, "for fit JSON"),
            (
                r#"{"seconds":30,"fade_seconds":31}"#,
                Use::Deliver,
                "fade_seconds",
            ),
            (
                r#"{"seconds":30,"fade_seconds":-1}"#,
                Use::Deliver,
                "fade_seconds",
            ),
            (
                r#"{"seconds":30,"target_lufs":3}"#,
                Use::Deliver,
                "target_lufs",
            ),
            (
                r#"{"seconds":30,"ceiling_dbfs":0.5}"#,
                Use::Check,
                "ceiling_dbfs",
            ),
            (r#"[30]"#, Use::Fit, "invalid fit request"),
        ] {
            let err = parse(json, usage).unwrap_err();
            assert!(err.contains(why), "{json}: {err}");
        }
        let many: Vec<Value> = (0..257)
            .map(|i| json!({"id": format!("m{i}"), "at": 1}))
            .collect();
        let err = parse(
            &json!({"seconds": 30, "markers": many}).to_string(),
            Use::Fit,
        )
        .unwrap_err();
        assert!(err.contains("at most 256"), "{err}");
        let r = parse(r#"{"seconds":30}"#, Use::Deliver).unwrap();
        assert_eq!((r.frames(), r.fade(), r.ceiling()), (1_440_000, 1., None));
        let r = parse(r#"{"seconds":30,"target_lufs":-16}"#, Use::Deliver).unwrap();
        assert_eq!(r.ceiling(), Some(-1.));
        let r = parse(r#"{"seconds":30,"ceiling_dbfs":-3}"#, Use::Deliver).unwrap();
        assert_eq!(r.ceiling(), Some(-3.));
        // The same timing object works for all three commands.
        let shared = r#"{"seconds":30,"markers":[{"id":"x","at":0},{"id":"y","at":30,"land":"note"}],"tolerance_ms":1,"subdivision":4,"beats_per_bar":3,"land":"grid"}"#;
        for usage in [Use::Fit, Use::Check, Use::Deliver] {
            parse(shared, usage).unwrap();
        }
    }

    fn fit_json(v: Value) -> Value {
        fit(&v.to_string()).unwrap()
    }

    #[test]
    fn markers_built_from_a_tempo_all_land_on_it() {
        // Five markers on half beats of 96 BPM (0.3125 s apart).
        let at = |half: u32| f64::from(half) * 0.3125;
        let markers: Vec<Value> = [7, 19, 30, 51, 88]
            .iter()
            .enumerate()
            .map(|(i, h)| json!({"id": format!("m{i}"), "at": at(*h)}))
            .collect();
        let r = fit_json(
            json!({"seconds": 30, "markers": markers, "subdivision": 2, "tolerance_ms": 1}),
        );
        assert_eq!(r["all_land"], true);
        let top = &r["candidates"][0];
        assert_eq!(top["misses"], json!([]));
        // 96 or a multiple of it lands exactly; 96 is the slowest such tempo.
        assert_eq!(top["bpm"], 96.);
        assert_eq!(top["worst_error_ms"], 0.);
        assert_eq!(top["markers"][0]["bar"], 1);
        assert_eq!(top["markers"][0]["beat"], 4.5);
        assert_eq!(top["markers"][4]["score_beat"], 44.);
        assert_eq!(top["bars"], 12); // 12 bars of 2.5 s = 30 s
        assert_eq!(top["ending_seconds"], 0.);
    }

    #[test]
    fn markers_that_cannot_all_land_are_named() {
        // 0.1 s and 0.13 s apart cannot both be within 1 ms of a beat below 180 BPM.
        let r = fit_json(json!({"seconds": 10, "tolerance_ms": 1, "markers": [
            {"id": "a", "at": 1.0}, {"id": "b", "at": 1.1}, {"id": "c", "at": 1.23}]}));
        assert_eq!(r["all_land"], false);
        for c in r["candidates"].as_array().unwrap() {
            let misses = c["misses"].as_array().unwrap();
            assert!(!misses.is_empty());
            let named: Vec<&str> = c["markers"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["lands"] == false)
                .map(|m| m["id"].as_str().unwrap())
                .collect();
            assert_eq!(
                misses
                    .iter()
                    .map(|m| m.as_str().unwrap())
                    .collect::<Vec<_>>(),
                named
            );
            // Every marker is reported, landed or not.
            assert_eq!(c["markers"].as_array().unwrap().len(), 3);
        }
    }

    #[test]
    fn no_markers_one_marker_and_the_ends() {
        let r = fit_json(json!({"seconds": 30}));
        let top = &r["candidates"][0];
        assert_eq!(
            (top["bpm"].as_f64(), top["ending_seconds"].as_f64()),
            (Some(64.), Some(0.))
        );
        assert_eq!(r["candidates"].as_array().unwrap().len(), 5);
        // Distinct grids: no two candidates with the same number of bars.
        let bars: BTreeSet<u64> = r["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["bars"].as_u64().unwrap())
            .collect();
        assert_eq!(bars.len(), 5);
        let r = fit_json(json!({"seconds": 30, "markers": [{"id": "one", "at": 7.5}]}));
        assert_eq!(r["candidates"][0]["worst_error_ms"], 0.);
        // A marker at the very end is on the final barline at best: no note can
        // start there, so it is a miss with a reason, never silently landed.
        let r = fit_json(
            json!({"seconds": 30, "markers": [{"id": "start", "at": 0}, {"id": "end", "at": 30}]}),
        );
        assert_eq!(r["all_land"], false);
        let top = &r["candidates"][0];
        assert_eq!(top["misses"], json!(["end"]));
        assert_eq!(top["markers"][0]["lands"], true);
        assert_eq!(top["markers"][0]["frame"], 0);
        assert_eq!(top["markers"][1]["within"], true);
        assert_eq!(top["markers"][1]["in_score"], false);
        assert!(
            top["markers"][1]["reason"]
                .as_str()
                .unwrap()
                .contains("final barline")
        );
    }

    #[test]
    fn tolerances_from_one_millisecond_up_decide_the_misses() {
        let markers =
            json!([{"id": "a", "at": 4.2}, {"id": "b", "at": 9.5}, {"id": "c", "at": 21.0}]);
        let mut last = usize::MAX;
        for tol in [1., 2., 5., 10., 20., 50., 100.] {
            let r = fit_json(json!({"seconds": 30, "markers": markers, "tolerance_ms": tol}));
            for c in r["candidates"].as_array().unwrap() {
                for m in c["markers"].as_array().unwrap() {
                    let frames = m["error_frames"].as_i64().unwrap().unsigned_abs() as f64;
                    assert_eq!(m["within"], frames <= tol * 48.);
                }
            }
            let misses = r["candidates"][0]["misses"].as_array().unwrap().len();
            assert!(misses <= last, "{tol}");
            last = misses;
        }
        assert_eq!(last, 0);
    }

    #[test]
    fn the_search_is_bounded_and_finer_steps_find_finer_tempos() {
        let r = fit_json(
            json!({"seconds": 30, "markers": [{"id": "a", "at": 4.2}], "bpm_min": 30, "bpm_max": 300, "bpm_step": 0.01, "count": 20}),
        );
        assert_eq!(r["searched"]["tempos"], 27_001);
        assert_eq!(r["candidates"].as_array().unwrap().len(), 20);
        let err = fit(r#"{"seconds":30,"bpm_min":100.01,"bpm_max":100.99}"#).unwrap_err();
        assert!(err.contains("no tempo"), "{err}");
        let r =
            fit_json(json!({"seconds": 30, "bpm_min": 100.5, "bpm_max": 100.5, "bpm_step": 0.5}));
        assert_eq!(r["candidates"][0]["bpm"], 100.5);
    }

    #[test]
    fn markers_on_the_tolerance_are_decided_on_whole_frames() {
        // 120 BPM, half beats (12,000 frames), 10 ms = 480 frames. Each of
        // these is exactly 480 frames after a grid line: within, every time.
        let req = |at: f64| {
            json!({"seconds": 30, "markers": [{"id": "m", "at": at}], "tolerance_ms": 10,
                   "subdivision": 2, "bpm_min": 120, "bpm_max": 120})
        };
        let one = 1. / 48_000.;
        for at in [0.51, 4.01, 21.01] {
            let r = fit_json(req(at));
            let m = &r["candidates"][0]["markers"][0];
            assert_eq!(m["error_frames"], -480, "{at}");
            assert_eq!(m["error_ms"], -10., "{at}");
            assert_eq!(m["within"], true, "{at}");
            // One frame further: a miss. One frame nearer: within.
            let r = fit_json(req(at + one));
            let m = &r["candidates"][0]["markers"][0];
            assert_eq!(
                (m["error_frames"].as_i64(), m["within"].as_bool()),
                (Some(-481), Some(false)),
                "{at}"
            );
            let r = fit_json(req(at - one));
            assert_eq!(r["candidates"][0]["markers"][0]["within"], true, "{at}");
        }
        // The other side of the grid line.
        let r = fit_json(req(0.49));
        assert_eq!(r["candidates"][0]["markers"][0]["error_frames"], 480);
        assert_eq!(r["candidates"][0]["markers"][0]["within"], true);
        let r = fit_json(req(0.49 - one));
        assert_eq!(r["candidates"][0]["markers"][0]["within"], false);
        assert!(within(480, 10.) && !within(481, 10.) && within(-480, 10.) && !within(-481, 10.));
        assert_eq!(ms(1), 1. / 48.);
    }

    #[test]
    fn a_marker_no_note_can_reach_is_a_miss() {
        // The longest score is 360 s; 550 s is in padded silence.
        let r = fit_json(json!({"seconds": 600, "markers": [{"id": "late", "at": 550}]}));
        assert_eq!(r["all_land"], false);
        for c in r["candidates"].as_array().unwrap() {
            assert_eq!(c["misses"], json!(["late"]));
            let m = &c["markers"][0];
            assert_eq!(
                (
                    m["in_score"].as_bool(),
                    m["in_print"].as_bool(),
                    m["lands"].as_bool()
                ),
                (Some(false), Some(false), Some(false))
            );
            assert!(m["reason"].as_str().unwrap().contains("final barline"));
        }
        assert_eq!(unreachable(10, 11, 100), None);
        assert!(unreachable(11, 11, 100).is_some());
        // A note on the last frame of the file would not sound in it.
        assert!(
            unreachable(99, 200, 100)
                .unwrap()
                .contains("end of the file")
        );
        assert_eq!(unreachable(98, 200, 100), None);
    }

    #[test]
    fn the_default_fade_fits_any_length_and_an_explicit_one_must() {
        for seconds in [0.4, 0.999, 1., 1.001, 3.] {
            let r = parse(&json!({"seconds": seconds}).to_string(), Use::Deliver).unwrap();
            assert_eq!(r.fade(), f64::min(seconds, 1.), "{seconds}");
        }
        let r = parse(r#"{"seconds":0.4,"fade_seconds":0.4}"#, Use::Deliver).unwrap();
        assert_eq!(r.fade(), 0.4);
        let err = parse(r#"{"seconds":0.4,"fade_seconds":0.5}"#, Use::Deliver).unwrap_err();
        assert!(err.contains("fade_seconds must be in 0..=0.4"), "{err}");
    }
}
