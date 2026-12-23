use super::{Curve, Param, Point};
use crate::model::Layer;

const WINDOW: usize = 192; // causal 4 ms boxcar at 48 kHz

/// Construct once per validated layer. Advance immediately before each frame,
/// starting with frame zero; no allocations during playback.
#[derive(Clone)]
pub struct Cursor {
    frame: usize,
    values: [Option<f32>; Param::ALL.len()],
    noise_wet: [f32; 2],
    tracks: Vec<Track>,
    /// Lines with one point, on controls with a field of their own: what a hand
    /// shifts, since the line wins over the field.
    still: Vec<(Param, f32)>,
    /// The noise filters that a hand holds.
    through: [Option<Through>; 2],
    pace: Option<Pace>,
    #[cfg(debug_assertions)]
    left_out: Vec<Param>,
}

/// A noise filter held by a hand. Zero is no filter, so it is faded in and out
/// over the window that a line takes for it.
#[derive(Clone, Copy)]
struct Through {
    open: bool,
    hz: f32,
    count: usize,
}

/// How long a beat of a synced LFO lasts where the tempo changes, for a hand.
#[derive(Clone)]
struct Pace {
    /// From which frame on, and how many beats of the uniform axis.
    beats: std::sync::Arc<[(usize, f64)]>,
    next: usize,
    /// The cycle in written beats, unless the score moves it.
    held: Option<f64>,
    line: bool,
}

impl Pace {
    fn at(&mut self, frame: usize) -> f64 {
        while self.beats.get(self.next).is_some_and(|b| b.0 <= frame) {
            self.next += 1;
        }
        self.beats[self.next.max(1) - 1].1
    }
}

fn shifted(value: f64, (by, times): (f32, bool), param: Param) -> f64 {
    let (by, spec) = (f64::from(by), param.spec());
    let value = if times { value * by } else { value + by };
    value.clamp(spec.min, spec.max)
}

fn noise_filter(param: Param) -> Option<usize> {
    match param {
        Param::NoiseLowpassHz => Some(0),
        Param::NoiseHighpassHz => Some(1),
        _ => None,
    }
}

#[derive(Clone)]
struct Track {
    param: Param,
    points: Vec<Point>,
    next: usize,
    logarithmic: bool,
    smooth: Option<Window>,
    noise: Option<(usize, usize)>, // filter index and active samples in its window
    /// What a hand adds to it, or multiplies it by when that is said.
    shift: Option<(f32, bool)>,
}

#[derive(Clone)]
struct Window {
    samples: [f64; WINDOW],
    sum: f64,
    last: f64,
    equal: usize,
}

impl Window {
    fn push(&mut self, frame: usize, value: f64) -> f64 {
        if value == self.last {
            if self.equal == WINDOW {
                return value;
            }
            self.equal += 1;
        } else {
            self.last = value;
            self.equal = 1;
        }
        let slot = &mut self.samples[frame % WINDOW];
        self.sum += value - *slot;
        *slot = value;
        if self.equal == WINDOW {
            // Exact returns (including mute and bypass), without rounding residue.
            self.sum = value * WINDOW as f64;
            value
        } else {
            self.sum / WINDOW as f64
        }
    }
}

fn interpolate(a: f64, b: f64, u: f64, log: bool) -> f64 {
    if u <= 0. || a == b {
        a
    } else if u >= 1. {
        b
    } else if log {
        a * (b / a).powf(u)
    } else {
        a + (b - a) * u
    }
}

impl Track {
    /// The value at a time in the unit of the points, which must not run back.
    fn sample(&mut self, time: f64) -> f64 {
        while self.next < self.points.len() && self.points[self.next].beat <= time {
            self.next += 1;
        }
        if self.next == 0 {
            return self.points[0].value;
        }
        let a = self.points[self.next - 1];
        let Some(b) = self.points.get(self.next) else {
            return a.value;
        };
        let t = (time - a.beat) / (b.beat - a.beat);
        let u = match a.curve {
            Curve::Hold => 0.,
            Curve::Linear => t,
            Curve::Smooth => t * t * (3. - 2. * t),
            Curve::Exponential => ((4. * t).exp2() - 1.) / 15.,
            Curve::Log => (1. + 15. * t).log2() / 4.,
            Curve::Bezier => {
                let s = 1. - t;
                3. * s * t * (s * a.c1.unwrap() + t * a.c2.unwrap()) + t * t * t
            }
        };
        interpolate(a.value, b.value, u, self.logarithmic)
    }
}

/// The values of a lane or gesture link at rising beats, before any smoothing.
pub(crate) fn follow(layer: &Layer, param: Param) -> Option<impl FnMut(f64) -> f64> {
    let logarithmic = param.spec().scale == "log";
    let lane = layer.lanes.iter().find(|l| l.param == param);
    let (points, link) = match lane {
        Some(lane) => (&lane.points, None),
        None => layer.gestures.iter().find_map(|g| {
            let link = g.links.iter().find(|link| link.param == param)?;
            Some((&g.points, Some((link.from, link.to))))
        })?,
    };
    let mut points = points.clone();
    if let Some((a, b)) = link {
        for p in &mut points {
            p.value = interpolate(a, b, p.value, logarithmic);
        }
    }
    let mut track = Track {
        param,
        points,
        next: 0,
        logarithmic,
        smooth: None,
        noise: None,
        shift: None,
    };
    Some(move |beat| track.sample(beat))
}

impl Cursor {
    pub fn new(layer: &Layer, beat: f64) -> Self {
        let mut result = Self {
            frame: 0,
            values: [None; Param::ALL.len()],
            noise_wet: [1.; 2],
            tracks: vec![],
            still: vec![],
            through: [None; 2],
            pace: None,
            #[cfg(debug_assertions)]
            left_out: vec![],
        };
        let mut add = |param: Param, points: &[Point], link: Option<(f64, f64)>| {
            let spec = param.spec();
            let logarithmic = spec.scale == "log";
            let mut points = points.to_vec();
            for p in &mut points {
                // Once converted, the track clock uses integer frame positions.
                p.beat = (p.beat * beat).round();
                if let Some((a, b)) = link {
                    p.value = interpolate(a, b, p.value, logarithmic);
                }
            }
            let first = points[0].value;
            result.values[param as usize] = Some(first as f32);
            if points.len() == 1 && param.fixed().is_none() {
                result.still.push((param, first as f32));
            }
            if points.len() > 1 {
                // The delay crossfades to a new time by itself. Smoothing a
                // synced one up from 0 would ask for the shortest time first,
                // and a synced LFO would lose its place in the bar.
                let smoothed = spec.scope != "onset"
                    && !matches!(param, Param::DelaySyncBeats | Param::LfoSyncBeats);
                result.tracks.push(Track {
                    param,
                    points,
                    next: 0,
                    logarithmic,
                    shift: None,
                    noise: noise_filter(param)
                        .map(|index| (index, if first > 0. { WINDOW } else { 0 })),
                    smooth: smoothed.then_some(Window {
                        samples: [first; WINDOW],
                        sum: first * WINDOW as f64,
                        last: first,
                        equal: WINDOW,
                    }),
                });
            }
        };
        for lane in &layer.lanes {
            add(lane.param, &lane.points, None);
        }
        for g in &layer.gestures {
            for link in &g.links {
                add(link.param, &g.points, Some((link.from, link.to)));
            }
        }
        result
    }

    /// Follows only these moving controls, for a reader that asks for no other.
    /// Those left out would keep their first value, so debug builds refuse to
    /// give it.
    pub(crate) fn follow_only(mut self, wanted: impl Fn(Param) -> bool) -> Self {
        self.tracks.retain(|t| {
            let kept = wanted(t.param);
            #[cfg(debug_assertions)]
            if !kept {
                self.left_out.push(t.param);
            }
            kept
        });
        self
    }

    /// What the effects stage reads, and no voice or noise bed does.
    pub(crate) fn effect(param: Param) -> bool {
        matches!(
            param,
            Param::DelaySend
                | Param::DelayMs
                | Param::DelaySyncBeats
                | Param::DelayFeedback
                | Param::DelayHz
                | Param::DelayLevel
                | Param::PingPong
                | Param::RoomSend
                | Param::RoomDecay
                | Param::RoomDamping
                | Param::RoomLevel
                | Param::ChorusSend
                | Param::Dry
                | Param::HighPassHz
                | Param::LowPassHz
                | Param::PassResonance
                | Param::EqDb
                | Param::EqHz
                | Param::EqQ
                | Param::VowelSound
                | Param::VowelMix
                | Param::CompMix
                | Param::CompAttackMs
                | Param::CompReleaseMs
                | Param::Ratio
                | Param::ThresholdDb
                | Param::MakeupDb
                | Param::Color
                | Param::Crush
                | Param::Fold
                | Param::HardClip
                | Param::Width
                | Param::Pan
                | Param::Gain
        )
    }

    #[inline]
    pub fn active(&self, param: Param) -> bool {
        self.values[param as usize].is_some()
    }

    #[inline]
    pub fn get(&self, param: Param) -> Option<f32> {
        #[cfg(debug_assertions)]
        assert!(!self.left_out.contains(&param), "{param:?} is not followed");
        self.values[param as usize]
    }

    pub(crate) fn noise_wet(&self) -> [f32; 2] {
        self.noise_wet
    }

    /// Gives a hand the beats of a synced LFO where the tempo changes. `held` is
    /// the cycle the score has when it does not move it; `line` says it does.
    pub(crate) fn keep_pace(
        &mut self,
        beats: &[(f64, f64)],
        beat: f64,
        held: Option<f64>,
        line: bool,
    ) {
        if beats.is_empty() {
            return;
        }
        if !line {
            self.tracks.retain(|t| t.param != Param::LfoSyncBeats);
        }
        let frame = |&(at, length): &(f64, f64)| ((at * beat).round() as usize, length);
        self.pace = Some(Pace {
            beats: beats.iter().map(frame).collect(),
            next: 0,
            held,
            line,
        });
    }

    /// Whether the score as it is written leaves the cycle of a synced LFO where
    /// it is, though on the uniform axis it moves with the tempo.
    pub(crate) fn paced(&self) -> bool {
        self.pace.as_ref().is_some_and(|p| !p.line)
    }

    /// Holds a control nothing in the score writes at this value from the next
    /// frame on, as a lane with one point would. Allocates nothing.
    pub(crate) fn hold(&mut self, param: Param, value: f32) {
        if let Some(pace) = &mut self.pace
            && param == Param::LfoSyncBeats
        {
            pace.held = Some(value.into());
            return;
        }
        if let Some(index) = noise_filter(param) {
            let now = self.values[param as usize].unwrap_or(0.);
            let mut held = self.through[index].unwrap_or(Through {
                open: now > 0.,
                hz: now,
                count: if now > 0. { WINDOW } else { 0 },
            });
            held.open = value > 0.;
            if held.open {
                held.hz = value;
            }
            if self.frame == 0 {
                held.count = if held.open { WINDOW } else { 0 };
            }
            self.through[index] = Some(held);
        }
        self.values[param as usize] = Some(value);
    }

    /// Lets go of a control that nothing in the score writes, as if no hand had
    /// ever held it.
    pub(crate) fn free(&mut self, param: Param) {
        self.values[param as usize] = None;
    }

    /// Shifts what the score writes for a control, from the next frame on, within
    /// the control's limits. Allocates nothing.
    pub(crate) fn shift(&mut self, param: Param, by: f32, times: bool) {
        let rest = if times { 1. } else { 0. };
        let shift = (by != rest).then_some((by, times));
        let still = self.still.iter().find(|s| s.0 == param);
        if let Some(&(_, value)) = still {
            let there = shift.map_or(value, |s| shifted(value.into(), s, param) as f32);
            self.values[param as usize] = Some(there);
        }
        for track in self.tracks.iter_mut().filter(|t| t.param == param) {
            track.shift = shift;
            // From the start it is a line that was written so.
            if self.frame == 0 {
                let first = track.points[0].value;
                let first = shift.map_or(first, |s| shifted(first, s, param));
                if let Some(window) = &mut track.smooth {
                    *window = Window {
                        samples: [first; WINDOW],
                        sum: first * WINDOW as f64,
                        last: first,
                        equal: WINDOW,
                    };
                }
                if let Some((_, count)) = &mut track.noise {
                    *count = if first > 0. { WINDOW } else { 0 };
                }
            }
        }
    }

    pub fn advance(&mut self) {
        let pace = self.pace.as_mut().map(|p| p.at(self.frame));
        for track in &mut self.tracks {
            let mut value = track.sample(self.frame as f64);
            if let Some(shift) = track.shift {
                // Before it is smoothed, as the points of a line are.
                let unit = pace.filter(|_| track.param == Param::LfoSyncBeats);
                let unit = unit.unwrap_or(1.);
                value = shifted(value / unit, shift, track.param) * unit;
            }
            if let Some(window) = &mut track.smooth {
                // Zero means bypass, not a cutoff. Average only active Hz and
                // crossfade by their share of the same causal smoothing window.
                if let Some((index, count)) = &mut track.noise {
                    *count -= usize::from(window.samples[self.frame % WINDOW] > 0.);
                    *count += usize::from(value > 0.);
                    self.noise_wet[*index] = *count as f32 / WINDOW as f32;
                }
                value = window.push(self.frame, value);
                if let Some((_, count)) = track.noise {
                    value = if count == 0 {
                        0.
                    } else {
                        value / (count as f64 / WINDOW as f64)
                    };
                }
            }
            self.values[track.param as usize] = Some(value as f32);
        }
        if let (Some(pace), Some(length)) = (&self.pace, pace)
            && let Some(beats) = pace.held
        {
            self.values[Param::LfoSyncBeats as usize] = Some((beats * length) as f32);
        }
        for (index, held) in self.through.iter_mut().enumerate() {
            if let Some(Through { open, hz, count }) = held {
                *count = if *open {
                    (*count + 1).min(WINDOW)
                } else {
                    count.saturating_sub(1)
                };
                let param = [Param::NoiseLowpassHz, Param::NoiseHighpassHz][index];
                self.values[param as usize] = Some(if *count > 0 { *hz } else { 0. });
                self.noise_wet[index] = *count as f32 / WINDOW as f32;
            }
        }
        self.frame += 1;
    }
}
