//! Print one part into the score. No playback state, implicit clearing or patch changes.
use crate::model::{Note, PPQ, Project, present, tick, tick_at};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_SLOTS: u32 = 8192;
pub(crate) const MAX_CYCLE: usize = 128;
pub(crate) const ORDERS: [&str; 5] = ["played", "up", "down", "up_down", "down_up"];
pub(crate) const PHASES: [&str; 2] = ["reset", "continue"];
pub(crate) const RHYTHM_PATTERN: &str = "^[xX.]{1,128}$";

/// The defaults of the optional fields, for `schema`.
pub(crate) fn defaults() -> Value {
    json!({"order": "played", "octave": 0, "octaves": one(), "range": register(), "phase": reset(),
           "rhythm": pulse(), "gate": gate(), "vel": velocity(), "accent": accent()})
}

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pattern {
    layer: String,
    start: f64,
    end: f64,
    step: f64,
    #[serde(default, deserialize_with = "present")]
    key: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    chord: Option<Vec<u8>>,
    #[serde(default, deserialize_with = "present")]
    held: Option<String>,
    #[serde(default)]
    order: Order,
    #[serde(default)]
    octave: i8,
    #[serde(default = "one")]
    octaves: u8,
    #[serde(default = "register")]
    range: [u8; 2],
    #[serde(default = "reset")]
    phase: String,
    #[serde(default = "pulse")]
    rhythm: String,
    #[serde(default, deserialize_with = "present")]
    euclid: Option<[u8; 2]>,
    #[serde(default)]
    rotate: u8,
    #[serde(default = "gate")]
    gate: f64,
    #[serde(default = "velocity")]
    vel: u8,
    #[serde(default = "accent")]
    accent: u8,
    #[serde(default)]
    omit: f64,
    #[serde(default)]
    vary: u8,
    #[serde(default, deserialize_with = "present")]
    seed: Option<u64>,
    #[serde(default)]
    cut: bool,
}

fn one() -> u8 {
    1
}
fn register() -> [u8; 2] {
    [0, 127]
}
fn reset() -> String {
    "reset".into()
}
fn pulse() -> String {
    "x".into()
}
fn gate() -> f64 {
    0.75
}
fn velocity() -> u8 {
    80
}
fn accent() -> u8 {
    104
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Order {
    Named(String),
    Custom(Vec<u8>),
}

impl Default for Order {
    fn default() -> Self {
        Self::Named("played".into())
    }
}

fn beats(t: u32) -> f64 {
    f64::from(t) / f64::from(PPQ)
}

// Remove only arithmetic noise, e.g. an off computed as start + length.
fn ticks(b: f64) -> f64 {
    let t = b * f64::from(PPQ);
    if (t - t.round()).abs() <= 8. * f64::EPSILON * t {
        t.round()
    } else {
        t
    }
}

struct Grid {
    origin: u32,
    start: u32,
    end: u32,
    step: u32,
    length: u32,
}

impl Pattern {
    fn grid(&self, limit: f64) -> Result<Grid, String> {
        // One rule per message, each naming its field; together exactly the
        // rules this always had.
        let window =
            "expected start < end and positive step on the 480 PPQ grid within the project";
        if self.start < 0. {
            return Err(format!(
                "pattern.start must be at least 0, got {}; {window}",
                self.start
            ));
        }
        if self.start >= self.end {
            return Err(format!(
                "pattern.end must be above start ({}), got {}; {window}",
                self.start, self.end
            ));
        }
        if self.end > limit {
            return Err(format!(
                "pattern.end must be at most the project's beats ({limit}), got {}; {window}",
                self.end
            ));
        }
        if !(0. < self.step && self.step <= limit) {
            return Err(format!(
                "pattern.step must be above 0 and at most the project's beats ({limit}), got {}; {window}",
                self.step
            ));
        }
        for (name, b) in [
            ("start", self.start),
            ("end", self.end),
            ("step", self.step),
        ] {
            if ticks(b).fract() != 0. {
                return Err(format!(
                    "pattern.{name} must be on the {PPQ} PPQ grid (a whole number of 1/{PPQ} beats), got {b}; {window}"
                ));
            }
        }
        let (start, end, step) = (tick(self.start), tick(self.end), tick(self.step));
        let origin = match self.phase.as_str() {
            "reset" => start,
            "continue" => 0,
            other => {
                return Err(format!(
                    "pattern.phase must be reset or continue, got {:?}",
                    crate::model::clip(other)
                ));
            }
        };
        if step == 0 || start == end || (end - origin).div_ceil(step) > MAX_SLOTS {
            return Err(format!(
                "pattern.step: expected 1..={MAX_SLOTS} slots including continued phase, got {} from {} to {} by {}",
                (end - origin).div_ceil(step.max(1)),
                beats(origin),
                self.end,
                self.step
            ));
        }
        // Already in ticks: use the same noise-tolerant half-up rule as MIDI.
        let length = tick_at(self.gate * f64::from(step), 1);
        if !(0. < self.gate && self.gate <= 1.) || length == 0 {
            return Err(format!(
                "pattern.gate must be in (0,1] (above 0 and at most 1) and round to at least one tick (gate × step at least 1/{PPQ} beat), got {}",
                self.gate
            ));
        }
        if !(1..=MAX_CYCLE).contains(&self.rhythm.len())
            || !self.rhythm.bytes().all(|b| matches!(b, b'x' | b'X' | b'.'))
        {
            return Err(format!(
                "pattern.rhythm: expected rhythm of 1..128 x X . slots ({RHYTHM_PATTERN}: 1..={MAX_CYCLE} characters, each x, X or .), got {:?}",
                crate::model::clip(&self.rhythm)
            ));
        }
        if usize::from(self.rotate) >= MAX_CYCLE {
            return Err(format!(
                "pattern.rotate must be in 0..={}, got {}",
                MAX_CYCLE - 1,
                self.rotate
            ));
        }
        if let Some([hits, steps]) = self.euclid
            && (hits > steps || steps == 0 || usize::from(steps) > MAX_CYCLE)
        {
            return Err(format!(
                "pattern.euclid expects [hits, steps], 0 <= hits <= steps <= 128, steps > 0; got [{hits}, {steps}]"
            ));
        }
        if self.vary > 12 {
            return Err(format!("pattern.vary must be in 0..=12, got {}", self.vary));
        }
        if self.vel <= self.vary || self.vel > 127 - self.vary {
            return Err(format!(
                "pattern.vel must be in {}..={} (1..=127 with room for vary ±{}), got {}",
                self.vary + 1,
                127 - self.vary,
                self.vary,
                self.vel
            ));
        }
        if !(1..=127).contains(&self.accent) {
            return Err(format!(
                "pattern.accent must be in 1..=127, got {}",
                self.accent
            ));
        }
        if self.rhythm.contains('X') && self.accent <= self.vel + self.vary {
            return Err(format!(
                "pattern.accent must be above vel + vary ({}) when rhythm has X: X must be louder; got {}",
                self.vel + self.vary,
                self.accent
            ));
        }
        if !(0. ..=1.).contains(&self.omit) {
            return Err(format!("pattern.omit must be in 0..=1, got {}", self.omit));
        }
        let valid_order = match &self.order {
            Order::Named(name) => ORDERS.contains(&name.as_str()),
            Order::Custom(indices) => {
                (1..=MAX_CYCLE).contains(&indices.len()) && indices.iter().all(|&i| i < 128)
            }
        };
        if !valid_order {
            return Err(format!(
                "pattern.order: expected played, up, down, up_down, down_up or 1..128 zero-based order indices: a string (one of those names) or an array of 1..=128 integers 0..=127, got {}",
                match &self.order {
                    Order::Named(name) => format!("{:?}", crate::model::clip(name)),
                    Order::Custom(indices) if indices.len() > 8 =>
                        format!("{} indexes", indices.len()),
                    Order::Custom(indices) => format!("{indices:?}"),
                }
            ));
        }
        Ok(Grid {
            origin,
            start,
            end,
            step,
            length,
        })
    }

    fn slot(&self, i: u32) -> u8 {
        let j = i + u32::from(self.rotate);
        if let Some([hits, steps]) = self.euclid
            && (j * u32::from(hits)) % u32::from(steps) >= u32::from(hits)
        {
            return b'.';
        }
        self.rhythm.as_bytes()[j as usize % self.rhythm.len()]
    }

    // Counter-based: changing a rest, source gap or omission cannot move later draws.
    fn strike(&self, slot: u8, i: u32, seed: u64) -> Option<u8> {
        if slot == b'X' {
            return Some(self.accent);
        }
        if self.vary == 0 && self.omit == 0. {
            return Some(self.vel);
        }
        let mut input = [0; 12];
        input[..8].copy_from_slice(&seed.to_le_bytes());
        input[8..].copy_from_slice(&i.to_le_bytes());
        let hash = blake3::hash(&input);
        let bytes = hash.as_bytes();
        let draw = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if f64::from(draw) < self.omit * 4294967296. {
            return None;
        }
        let offset = u16::from_le_bytes([bytes[4], bytes[5]]) % u16::from(2 * self.vary + 1);
        Some(self.vel - self.vary + offset as u8)
    }
}

#[derive(Clone, Copy)]
struct Tone {
    key: u8,
    on: u32,
    off: u32,
}

// Merge connected spans of each actual output pitch BEFORE rounding inwards.
// Another voice entering/leaving cannot cut a pedal. A real gap never ties.
fn source(p: &Project, spec: &Pattern) -> Result<Vec<Tone>, String> {
    let [lo, hi] = spec.range;
    if hi > 127 || lo > hi {
        return Err(format!(
            "pattern.range: expected range [low, high] in 0..127 with low <= high, got [{lo}, {hi}]"
        ));
    }
    if !(-3..=3).contains(&spec.octave) {
        return Err(format!(
            "pattern.octave must be in -3..=3, got {}",
            spec.octave
        ));
    }
    if !(1..=4).contains(&spec.octaves) {
        return Err(format!(
            "pattern.octaves must be in 1..=4, got {}",
            spec.octaves
        ));
    }
    let mut raw = Vec::new();
    let mut add = |key: u8, on: f64, off: f64| {
        for copy in 0..spec.octaves {
            let shift = spec.octave + copy as i8;
            let pitch = i16::from(key) + 12 * i16::from(shift);
            if (i16::from(lo)..=i16::from(hi)).contains(&pitch) {
                raw.push((on, copy, pitch as u8, off));
            }
        }
    };
    match (spec.key, &spec.chord, &spec.held) {
        (Some(key @ 0..=127), None, None) if spec.octaves == 1 => add(key, 0., p.beats),
        (None, Some(keys), None) if (1..=128).contains(&keys.len()) => {
            for (i, &key) in keys.iter().enumerate() {
                if key > 127 || keys[..i].contains(&key) {
                    return Err(format!(
                        "pattern.chord[{i}]: chord expects distinct MIDI keys 0..127, got {key}"
                    ));
                }
                add(key, 0., p.beats);
            }
        }
        (None, None, Some(id)) if id != &spec.layer => {
            let layer = p.layers.iter().find(|l| &l.id == id).ok_or_else(|| {
                format!(
                    "pattern.held: unknown held layer: {}; the layers are {}",
                    crate::model::clip(id),
                    crate::edit::layer_ids(p)
                )
            })?;
            for n in &layer.notes {
                add(n.key, n.beat, n.beat + n.len);
            }
        }
        _ => {
            let why = match (spec.key, &spec.chord, &spec.held) {
                (Some(key), None, None) if key > 127 => {
                    format!("pattern.key must be in 0..=127, got {key}")
                }
                (Some(_), None, None) => format!(
                    "pattern.octaves must be 1 with key, got {}; use chord for octave copies",
                    spec.octaves
                ),
                (None, Some(keys), None) => {
                    format!("pattern.chord: expected 1..=128 keys, got {}", keys.len())
                }
                (None, None, Some(id)) => {
                    format!(
                        "pattern.held must name a different layer than pattern.layer ({})",
                        crate::model::clip(id)
                    )
                }
                _ => "pattern: give exactly one of key, chord or held".into(),
            };
            return Err(format!(
                "{why}; choose one source: key 0..127 (one octave), chord of 1..128 keys, or a different held layer"
            ));
        }
    }
    if raw.is_empty() {
        return Err(format!(
            "pattern.range: source has no pitches in range [{lo}, {hi}] after octave {} and octaves {}",
            spec.octave, spec.octaves
        ));
    }
    // Stable simultaneous attacks: base voicing in score order, then its copies.
    raw.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut last: [Option<usize>; 128] = [None; 128];
    let mut spans: Vec<(u8, f64, f64)> = Vec::new();
    for (on, _, key, off) in raw {
        let prev = &mut last[usize::from(key)];
        if let Some(i) = *prev
            && on <= spans[i].2 + 8. * f64::EPSILON * on
        {
            spans[i].2 = spans[i].2.max(off);
        } else {
            *prev = Some(spans.len());
            spans.push((key, on, off));
        }
    }
    Ok(spans
        .into_iter()
        .map(|(key, on, off)| Tone {
            key,
            on: ticks(on).ceil() as u32,
            off: ticks(off).floor() as u32,
        })
        .collect())
}

#[derive(Default)]
struct Cursor {
    previous: Option<u8>,
    returning: bool,
    hits: usize,
}

impl Cursor {
    fn walk(&mut self, name: &str, chord: &[Tone]) -> usize {
        let n = chord.len();
        let down = matches!(name, "down" | "down_up");
        let Some(key) = self.previous else {
            return if down { n - 1 } else { 0 };
        };
        let Some(i) = chord.iter().position(|t| t.key == key) else {
            // Lost the last key: resume near it, not at a stale index or a new root.
            return chord
                .iter()
                .enumerate()
                .min_by_key(|(_, t)| t.key.abs_diff(key))
                .unwrap()
                .0;
        };
        let endpoint = if down ^ self.returning { 0 } else { n - 1 };
        if matches!(name, "up_down" | "down_up") && i == endpoint && n > 1 {
            self.returning = !self.returning;
        }
        if down ^ self.returning {
            (i + n - 1) % n
        } else {
            (i + 1) % n
        }
    }

    fn next(&mut self, order: &Order, chord: &[Tone]) -> Result<Tone, String> {
        let n = chord.len();
        let index = match order {
            Order::Custom(indices) => {
                if indices.iter().any(|&i| usize::from(i) >= n) {
                    return Err(format!(
                        "pattern.order: custom order exceeds current voicing ({n} keys): indexes must be below {n}"
                    ));
                }
                usize::from(indices[self.hits % indices.len()])
            }
            Order::Named(name) => self.walk(name, chord),
        };
        self.previous = Some(chord[index].key);
        self.hits += 1;
        Ok(chord[index])
    }
}

pub(crate) fn apply(project: &mut Project, pattern: Pattern) -> Result<(), String> {
    let grid = pattern.grid(project.beats)?;
    let mut spans = source(project, &pattern)?.into_iter().peekable();
    let seed = pattern.seed.unwrap_or(project.seed);
    let layer = project
        .layers
        .iter_mut()
        .find(|l| l.id == pattern.layer)
        .ok_or_else(|| {
            format!(
                "pattern.layer: unknown pattern layer: {}",
                crate::model::clip(&pattern.layer)
            )
        })?;
    let sorted = matches!(&pattern.order, Order::Named(name) if name != "played");
    let mut cursor = Cursor::default();
    let mut active: Vec<Tone> = Vec::new();
    let mut notes = Vec::new();
    for i in 0..(grid.end - grid.origin).div_ceil(grid.step) {
        let slot = pattern.slot(i);
        if slot == b'.' {
            continue;
        }
        let at = grid.origin + grid.step * i;
        active.retain(|t| t.off > at);
        while let Some(t) = spans.next_if(|t| t.on <= at) {
            if t.off > at {
                active.push(t);
            }
        }
        if active.is_empty() {
            continue;
        }
        if sorted {
            active.sort_unstable_by_key(|t| t.key);
        }
        let tone = cursor
            .next(&pattern.order, &active)
            .map_err(|e| format!("beat {}: {e}", beats(at)))?;
        // Replay a continued prefix for pitch only; never create a pickup at start.
        if at < grid.start {
            continue;
        }
        if let Some(vel) = pattern.strike(slot, i, seed) {
            let off = (at + grid.length).min(grid.end).min(tone.off);
            notes.push(Note {
                beat: beats(at),
                len: beats(off) - beats(at),
                key: tone.key,
                vel,
            });
        }
    }
    if pattern.cut {
        crate::edit::cut_earlier(layer.notes.iter_mut().chain(&mut notes).collect());
    }
    // Don't inadvertently turn a pre-existing mono attack into a joined note
    // (or steal the end of a hold). Polyphonic MIDI conflicts are validated
    // centrally for every edit; also check actual, unquantized overlaps here.
    let mono = layer.performance.is_some_and(|p| p.legato);
    for old in &layer.notes {
        let start = notes.partition_point(|n| tick(n.beat + n.len) < tick(old.beat));
        for n in notes[start..]
            .iter()
            .take_while(|n| tick(n.beat) <= tick(old.beat + old.len))
        {
            // A note just cut ends exactly where the next on its key starts.
            let cut = pattern.cut
                && n.key == old.key
                && (tick(old.beat + old.len) == tick(n.beat)
                    || tick(n.beat + n.len) == tick(old.beat));
            if (mono && !cut)
                || (n.key == old.key
                    && ticks(n.beat) < ticks(old.beat + old.len)
                    && ticks(old.beat) < ticks(n.beat + n.len))
            {
                return Err(format!(
                    "pattern conflicts with existing note at beat {} (key {}) on layer {}",
                    old.beat, old.key, pattern.layer
                ));
            }
        }
    }
    layer.notes.extend(notes);
    Ok(())
}

pub(crate) fn catalog() -> Value {
    json!({
        "op":"pattern", "writes":"append notes only; no clearing or patch changes",
        "required":["layer","start","end","step"],
        "time":{"unit":"beat","ppq":PPQ,"window":"[start,end)","max_slots_including_prefix":MAX_SLOTS,
            "phase":["reset","continue"],"default":"reset","continue":"replay grid and order from beat 0"},
        "one_of":{"key":"MIDI 0..127, one octave","chord":"1..128 distinct MIDI keys","held":"different layer id; score gates, not audio tails"},
        "order":{"default":"played","names":["played","up","down","up_down","down_up"],
            "alternate":"no doubled endpoints","custom":"array of 1..128 zero-based played indices"},
        "octave":{"default":0,"min":-3,"max":3},"octaves":{"default":one(),"min":1,"max":4},
        "range":{"default":register(),"unit":"inclusive MIDI keys; filter, never fold"},
        "rhythm":{"default":pulse(),"max_steps":MAX_CYCLE,"x":"hit","X":"protected accent",".":"rest"},
        "euclid":"[hits,steps], 0..steps hits, 1..128 steps; masks rhythm",
        "rotate":{"default":0,"min":0,"max":127,"unit":"slots ahead on both masks"},
        "gate":{"default":gate(),"unit":"fraction (0,1], nearest tick; 1 joins on a legato target"},
        "vel":{"default":velocity(),"min":1,"max":127},"accent":{"default":accent(),"min":1,"max":127},
        "vary":{"default":0,"min":0,"max":12,"unit":"± velocity on x"},
        "omit":{"default":0,"min":0,"max":1,"unit":"probability on x; pitch still advances"},
        "seed":{"default":"project seed","type":"u64"},
        "cut":{"default":false,"unit":"end an earlier note on the key where a new one starts, instead of refusing"},
        "examples":[
            {"op":"pattern","pattern":{"layer":"lead","start":0,"end":8,"step":0.5,"key":57,"euclid":[3,8],"rhythm":"Xxxxxxxx","vel":66,"vary":3,"seed":7}},
            {"op":"pattern","pattern":{"layer":"lead","start":0,"end":8,"step":0.5,"chord":[64,57,61],"order":[0,1,0,2],"rhythm":"X..x.x..","gate":0.5}},
            {"op":"pattern","pattern":{"layer":"lead","start":0,"end":8,"step":0.5,"held":"pad","range":[57,72],"order":"up_down","rhythm":".X..x.x.","vel":62,"accent":74,"gate":0.75}}
        ]
    })
}
