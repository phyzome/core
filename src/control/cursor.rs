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
    #[cfg(debug_assertions)]
    left_out: Vec<Param>,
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
                    noise: match param {
                        Param::NoiseLowpassHz => Some(0),
                        Param::NoiseHighpassHz => Some(1),
                        _ => None,
                    }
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

    /// Holds a control nothing in the score writes at this value from the next
    /// frame on, as a lane with one point would. Allocates nothing.
    pub(crate) fn hold(&mut self, param: Param, value: f32) {
        self.values[param as usize] = Some(value);
    }

    /// Shifts what the score writes for a control it moves, from the next frame
    /// on, within the control's limits. Allocates nothing.
    pub(crate) fn shift(&mut self, param: Param, by: f32, times: bool) {
        let rest = if times { 1. } else { 0. };
        for track in self.tracks.iter_mut().filter(|t| t.param == param) {
            track.shift = (by != rest).then_some((by, times));
        }
    }

    pub fn advance(&mut self) {
        for track in &mut self.tracks {
            let mut value = track.sample(self.frame as f64);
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
            let mut value = value as f32;
            if let Some((by, times)) = track.shift {
                let spec = track.param.spec();
                value = if times { value * by } else { value + by };
                value = value.clamp(spec.min as f32, spec.max as f32);
            }
            self.values[track.param as usize] = Some(value);
        }
        self.frame += 1;
    }
}
