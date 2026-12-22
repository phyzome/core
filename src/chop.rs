//! Cut a recording into slices and write them as ordinary clips, from a short
//! line of text. Nothing of the notation is kept in the score.
use crate::edit::clip_edit::MAX_CLIPS;
use crate::model::{BPM, Clip, MotionPoint, Project, present};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) const MAX_ROLL: usize = 64;
pub(crate) const MAX_POINTS: usize = 256;
pub(crate) const MAX_LINES: usize = 256;
pub(crate) const MAX_STEPS: f64 = 256.;
const MAX_LINE: usize = 1024;
pub(crate) const NAME_PATTERN: &str = "^[A-Za-z][A-Za-z0-9_]{0,15}$";
pub(crate) const LINE_PATTERN: &str = "^[-A-Za-z0-9_/.*^<> +]{1,1024}$";
/// A tape stop ends here: the slowest a clip can play.
const STOPPED: f64 = 1. / 16.;

/// The defaults of the optional fields, for `schema`.
pub(crate) fn defaults() -> Value {
    json!({"beat": 0, "step": step(), "from": 0, "gain": one(),
           "fade_in": fade_in(), "fade_out": fade_out()})
}

fn step() -> f64 {
    0.25
}
fn one() -> f64 {
    1.
}
fn fade_in() -> f64 {
    0.001
}
fn fade_out() -> f64 {
    0.004
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Chop {
    layer: String,
    source: String,
    converted: String,
    /// Where the first line starts, in score beats.
    #[serde(default)]
    beat: f64,
    /// Beats per step of the pattern.
    #[serde(default = "step")]
    step: f64,
    /// The part of the recording that is cut, in seconds.
    #[serde(default)]
    from: f64,
    to: f64,
    /// The recording's tempo. Without `at`, slice N starts N steps after `from`.
    #[serde(default, deserialize_with = "present")]
    bpm: Option<f64>,
    /// Slice N starts at `at[N]` seconds.
    #[serde(default, deserialize_with = "present")]
    at: Option<Vec<f64>>,
    /// More slices, by name, in seconds.
    #[serde(default)]
    names: BTreeMap<String, f64>,
    /// Tape speed; without it, the one that takes `bpm` to the score's tempo.
    #[serde(default, deserialize_with = "present")]
    speed: Option<f64>,
    #[serde(default = "one")]
    gain: f64,
    #[serde(default = "fade_in")]
    fade_in: f64,
    #[serde(default = "fade_out")]
    fade_out: f64,
    /// Steps every line must fill.
    #[serde(default, deserialize_with = "present")]
    bar: Option<f64>,
    pattern: Vec<String>,
}

#[derive(Debug, PartialEq)]
struct Token<'a> {
    /// `None` is a rest.
    slice: Option<&'a str>,
    steps: f64,
    reverse: bool,
    stop: bool,
    semitones: f64,
    gain: f64,
    roll: usize,
    bend: f64,
    /// Gains of the first and last hit of a roll.
    swell: [f64; 2],
}

/// `SLICE/STEPS` then any of `r`, `t`, `p-3`, `v0.5` and `*8^<`, in any order.
fn token(text: &str) -> Result<Token<'_>, String> {
    let split = |s: &'_ str, end: fn(char) -> bool| s.find(end).unwrap_or(s.len());
    let (slice, rest) = match text.strip_prefix('-') {
        Some(rest) => (None, rest),
        // Modifiers follow the length: a name may hold their letters.
        None => {
            let n = split(text, |c| !(c.is_ascii_alphanumeric() || c == '_'));
            (Some(&text[..n]), &text[n..])
        }
    };
    let number = |s: &'_ str| -> Result<(f64, usize), String> {
        let n = s.strip_prefix(['+', '-']).map_or(0, |_| 1);
        let n = n + split(&s[n..], |c| !(c.is_ascii_digit() || c == '.'));
        match s[..n].parse::<f64>() {
            Ok(x) if s[..n].ends_with(|c: char| c.is_ascii_digit()) => Ok((x, n)),
            _ => Err("expected a number".into()),
        }
    };
    let mut out = Token {
        slice,
        steps: 1.,
        reverse: false,
        stop: false,
        semitones: 0.,
        gain: 1.,
        roll: 1,
        bend: 0.,
        swell: [1.; 2],
    };
    if slice == Some("") {
        return Err("expected a slice number, a name or -".into());
    }
    let mut rest = rest;
    if let Some(s) = rest.strip_prefix('/') {
        let (x, n) = number(s)?;
        out.steps = x;
        rest = &s[n..];
    }
    if !(out.steps > 0. && out.steps <= MAX_STEPS) {
        return Err(format!("a length is above 0 and at most {MAX_STEPS} steps"));
    }
    let mut seen = String::new();
    while let Some(c) = rest.chars().next() {
        if slice.is_none() {
            return Err("a rest takes only a length".into());
        }
        if seen.contains(c) {
            return Err(format!("{c} is given twice"));
        }
        seen.push(c);
        rest = &rest[c.len_utf8()..];
        match c {
            'r' => out.reverse = true,
            't' => out.stop = true,
            'p' | 'v' => {
                let (x, n) = number(rest).map_err(|e| format!("{c}: {e}"))?;
                rest = &rest[n..];
                if c == 'p' {
                    out.semitones = x;
                } else {
                    out.gain = x;
                }
            }
            '*' => {
                let n = split(rest, |c| !c.is_ascii_digit());
                out.roll = rest[..n]
                    .parse()
                    .ok()
                    .filter(|n| (2..=MAX_ROLL).contains(n))
                    .ok_or(format!("* takes a count of 2 to {MAX_ROLL}"))?;
                rest = &rest[n..];
                let mut take = |c| match rest.strip_prefix(c) {
                    Some(tail) => {
                        rest = tail;
                        true
                    }
                    None => false,
                };
                if take('^') {
                    out.bend = 12.;
                } else if take('_') {
                    out.bend = -12.;
                }
                if take('<') {
                    out.swell = [0.35, 1.];
                } else if take('>') {
                    out.swell = [1., 0.25];
                }
            }
            _ => {
                return Err(format!(
                    "unexpected {c:?}; after SLICE/STEPS come r, t, p-3, v0.5 or *8 with ^ or _, < or >"
                ));
            }
        }
    }
    if out.stop && (out.roll > 1 || out.reverse) {
        return Err("t takes neither * nor r".into());
    }
    Ok(out)
}

impl Chop {
    /// The start of a slice in the recording, in seconds.
    fn slice(&self, name: &str) -> Result<f64, String> {
        let at = if let Ok(n) = name.parse::<usize>() {
            match (&self.at, self.bpm) {
                (Some(at), _) => *at
                    .get(n)
                    .ok_or(format!("slice {n} is not in at, which has {}", at.len()))?,
                (None, Some(bpm)) => self.from + n as f64 * self.step * 60. / bpm,
                (None, None) => return Err("a slice number needs bpm or at".into()),
            }
        } else {
            *self
                .names
                .get(name)
                .ok_or(format!("{name:?} is neither a slice number nor in names; marks such as r come after a length, as in 0/1r"))?
        };
        if !(self.from..self.to).contains(&at) {
            return Err(format!(
                "slice {name} starts at {at} seconds, outside from {} to {}",
                self.from, self.to
            ));
        }
        Ok(at)
    }

    fn check(&self) -> Result<(), String> {
        let range = crate::model::range;
        range("step", self.step, 1. / 64., 16.)?;
        range("from", self.from, 0., 600.)?;
        range("to", self.to, self.from, 600.)?;
        range("gain", self.gain, 0., 4.)?;
        range("fade_in", self.fade_in, 0., 1.)?;
        range("fade_out", self.fade_out, 0., 1.)?;
        if let Some(bpm) = self.bpm {
            range("bpm", bpm, BPM[0], BPM[1])?;
        }
        if let Some(speed) = self.speed {
            range("speed", speed, STOPPED, 16.)?;
        }
        if let Some(bar) = self.bar {
            range("bar", bar, 1. / 64., MAX_STEPS)?;
        }
        if self.at.as_ref().is_some_and(|at| at.len() > MAX_POINTS) || self.names.len() > MAX_POINTS
        {
            return Err(format!("at and names take up to {MAX_POINTS} slices each"));
        }
        for name in self.names.keys() {
            let mut letters = name.chars();
            if !letters.next().is_some_and(|c| c.is_ascii_alphabetic())
                || name.len() > 16
                || !letters.all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(format!("names: {name:?} must match {NAME_PATTERN}"));
            }
        }
        if !(1..=MAX_LINES).contains(&self.pattern.len()) {
            return Err(format!("pattern takes 1 to {MAX_LINES} lines"));
        }
        Ok(())
    }
}

/// Write the pattern, in place of this recording's clips that start inside it.
pub(crate) fn apply(project: &mut Project, chop: Chop) -> Result<(), String> {
    chop.check()?;
    let (bpm, score) = (project.bpm, project.beats);
    let points = project.tempo_map.clone();
    let clock = crate::tempo::Clock::new(bpm, &points, score);
    let layer = crate::edit::target(project, &chop.layer)?;
    if layer.voice != "audio" {
        return Err("chop requires voice audio".into());
    }
    if !(0.0..score).contains(&chop.beat) {
        return Err(format!("beat must be in 0..{score}, got {}", chop.beat));
    }
    let mut clips = vec![];
    let mut steps = 0.;
    for (i, line) in chop.pattern.iter().enumerate() {
        let start = steps;
        if line.len() > MAX_LINE {
            return Err(format!("pattern[{i}] is longer than {MAX_LINE} characters"));
        }
        for (j, text) in line.split(' ').filter(|t| !t.is_empty()).enumerate() {
            let place = |e: String| format!("pattern[{i}] token {j} ({text}): {e}");
            let token = token(text).map_err(place)?;
            let here = chop.beat + steps * chop.step;
            steps += token.steps;
            let end = chop.beat + steps * chop.step;
            // The sum of many short lengths may pass the last beat by a hair.
            if end > score + 1e-9 {
                return Err(place(format!(
                    "it ends at beat {end}, after the score's end at beat {score}"
                )));
            }
            if let Some(name) = token.slice {
                let from = chop.slice(name).map_err(place)?;
                let ends = [here, end.min(score)];
                chop.play(&token, from, ends, clock, &mut clips)
                    .map_err(place)?;
            }
        }
        let filled = steps - start;
        if let Some(bar) = chop.bar
            && (filled - bar).abs() > 1e-6
        {
            return Err(format!(
                "pattern[{i}] is {filled} steps long, and bar asks for {bar}"
            ));
        }
        if filled == 0. {
            return Err(format!("pattern[{i}] is empty"));
        }
    }
    let passage = clock.frame(chop.beat)..clock.frame(chop.beat + steps * chop.step);
    layer
        .clips
        .retain(|c| c.converted != chop.converted || !passage.contains(&c.timed_bounds(clock).0));
    layer.clips.extend(clips);
    Ok(())
}

impl Chop {
    fn play(
        &self,
        token: &Token<'_>,
        from: f64,
        [here, end]: [f64; 2],
        clock: crate::tempo::Clock<'_>,
        clips: &mut Vec<Clip>,
    ) -> Result<(), String> {
        let hits = token.roll as f64;
        let long = end - here;
        // The local tempo decides, so that a slice fills its steps on a ramp too.
        let frames = clock.frames(end) - clock.frames(here);
        let tape = self.speed.unwrap_or(match self.bpm {
            Some(bpm) => long * 60. * 48_000. / bpm / frames,
            None => 1.,
        });
        for hit in 0..token.roll {
            let along = if token.roll > 1 {
                hit as f64 / (hits - 1.)
            } else {
                0.
            };
            let beat = here + long * hit as f64 / hits;
            let until = clock.frame(here + long * (hit + 1) as f64 / hits);
            let room = until.saturating_sub(clock.frame(beat));
            let speed = tape * ((token.semitones + token.bend * along) / 12.).exp2();
            crate::model::range("the tape speed", speed, STOPPED, 16.)?;
            let mean = if token.stop {
                0.5 * (speed + STOPPED)
            } else {
                speed
            };
            let a = (from * 48_000.).round();
            let last = (self.to * 48_000.).round();
            let mut clip = Clip {
                source: self.source.clone(),
                converted: self.converted.clone(),
                start: None,
                beat: Some(beat),
                beat_offset_frames: None,
                from: a / 48_000.,
                to: (a + (room as f64 * mean).round().max(1.)).min(last) / 48_000.,
                speed: if token.stop { 1. } else { speed },
                pitch: 0.,
                formant_preservation: 0.,
                stretch: 1.,
                speed_curve: vec![],
                pitch_curve: vec![],
                correction_cents: vec![],
                stretch_curve: vec![],
                gain: self.gain
                    * token.gain
                    * (token.swell[0] + (token.swell[1] - token.swell[0]) * along),
                fade_in: 0.,
                fade_out: 0.,
                reverse: token.reverse,
                split_frames: None,
                tape_offset: None,
                samples: Default::default(),
            };
            if token.stop {
                clip.speed_curve = [(0., speed), (1., STOPPED)]
                    .map(|(at, value)| MotionPoint { at, value })
                    .to_vec();
            }
            // Rounding may add a frame: never run into the next slice.
            while clip.timed_bounds(clock).3 > room && clip.to > clip.from {
                clip.to = ((clip.to * 48_000.).round() - 1.) / 48_000.;
            }
            let played = clip.timed_bounds(clock).3 as f64 / 48_000.;
            if played == 0. || clip.to <= clip.from {
                return Err("shorter than one frame".into());
            }
            clip.fade_in = self.fade_in.min(played / 3.);
            clip.fade_out = self.fade_out.min(played / 3.);
            if clips.len() == MAX_CLIPS {
                return Err(format!("a layer can contain at most {MAX_CLIPS} clips"));
            }
            clips.push(clip);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_read_in_any_order_and_say_what_is_wrong() {
        let t = token("S4/2.5v.5p-3r*8^<").unwrap();
        assert_eq!((t.slice, t.steps, t.gain), (Some("S4"), 2.5, 0.5));
        assert_eq!((t.semitones, t.reverse, t.roll), (-3., true, 8));
        assert_eq!((t.bend, t.swell), (12., [0.35, 1.]));
        assert_eq!(token("12").unwrap().steps, 1.);
        assert_eq!(token("-/4").unwrap().slice, None);
        assert_eq!(token("7*3_>").unwrap().bend, -12.);
        for (text, why) in [
            ("/2", "slice number"),
            ("7+/2", "unexpected '+'"),
            ("3/", "a number"),
            ("3/0", "above 0"),
            ("3/2.", "a number"),
            ("3/2x", "unexpected 'x'"),
            ("3/2rr", "twice"),
            ("3/2p", "p: expected a number"),
            ("3/2*1", "2 to 64"),
            ("3/2*65", "2 to 64"),
            ("3/2t*4", "neither"),
            ("3/2^", "unexpected '^'"),
            ("-/2v1", "only a length"),
            ("3/2é", "unexpected"),
        ] {
            let e = token(text).unwrap_err();
            assert!(e.contains(why), "{text}: {e}");
        }
    }
}
