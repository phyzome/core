//! Score time. Integrate without rounding at markers; quantize only endpoints.
use crate::control::{self, Lane, Param, Point};
use crate::model::{BPM, Layer, PPQ, Project, range, tick};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const MINUTE: f64 = 60. * 48_000.;
/// Frames in the fastest turn of an LFO: thirty a second.
const SHORTEST: f64 = 1600.;
pub(crate) const MAX_POINTS: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    #[default]
    Step,
    Ramp,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TempoPoint {
    pub beat: f64,
    pub bpm: f64,
    #[serde(default)]
    pub curve: Curve,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock<'a> {
    bpm: f64,
    points: &'a [TempoPoint],
    variable: bool,
}

impl Project {
    pub(crate) fn clock(&self) -> Clock<'_> {
        Clock::new(self.bpm, &self.tempo_map, self.beats)
    }

    /// The existing DSP and cache consume a uniform time axis. Compile all
    /// scheduled events onto it together, never changing the editable score.
    /// Effects that are off are gone from it.
    pub(crate) fn scheduled(&self) -> Cow<'_, Self> {
        let clock = self.clock();
        let sounding = self.sounding();
        if !clock.variable() {
            return sounding;
        }
        let at = |b| clock.frame(b) as f64 / (MINUTE / self.bpm);
        let mut score = sounding.into_owned();
        score.tempo_map.clear();
        score.beats = at(self.beats);
        for layer in &mut score.layers {
            // Before the points move: this one reads them in written beats.
            let synced = clock.synced_lfo(layer, self.beats);
            for n in &mut layer.notes {
                let end = at(n.beat + n.len);
                n.beat = at(n.beat);
                n.len = end - n.beat;
            }
            for p in &mut layer.automation {
                p.beat = at(p.beat);
            }
            for p in layer
                .lanes
                .iter_mut()
                .flat_map(|l| &mut l.points)
                .chain(layer.gestures.iter_mut().flat_map(|g| &mut g.points))
            {
                p.beat = at(p.beat);
            }
            for c in &mut layer.clips {
                c.beat = c.beat.map(at);
            }
            if let Some(lane) = synced {
                for gesture in &mut layer.gestures {
                    gesture.links.retain(|l| l.param != Param::LfoSyncBeats);
                }
                layer.lanes.retain(|l| l.param != Param::LfoSyncBeats);
                layer.lanes.push(lane);
            }
        }
        Cow::Owned(score)
    }
}

impl Project {
    /// How many beats of the uniform axis a written beat of this layer's LFO
    /// lasts, from each beat of that axis on. `None` at one tempo.
    pub(crate) fn lfo_pace(&self, layer: &Layer) -> Option<Vec<(f64, f64)>> {
        let clock = self.clock();
        let points = clock
            .variable()
            .then(|| clock.lfo_turns(layer, self.beats, |_| 1.))?;
        Some(points.into_iter().map(|p| (p.beat, p.value)).collect())
    }
}

impl<'a> Clock<'a> {
    pub(crate) fn new(bpm: f64, points: &'a [TempoPoint], beats: f64) -> Self {
        // A step on the final barline affects no samples. Retain it in the
        // score for later length edits, but do count a ramp ending there.
        let variable = points.iter().enumerate().any(|(i, p)| {
            p.bpm != bpm && (p.beat < beats || (i > 0 && points[i - 1].curve == Curve::Ramp))
        });
        Self {
            bpm,
            points,
            variable,
        }
    }

    pub(crate) fn validate(self, beats: f64) -> Result<(), String> {
        if self.points.len() > MAX_POINTS {
            return Err(format!("tempo_map: maximum {MAX_POINTS} points"));
        }
        for (i, p) in self.points.iter().enumerate() {
            range(&format!("tempo_map[{i}].beat"), p.beat, 0., beats)?;
            range(&format!("tempo_map[{i}].bpm"), p.bpm, BPM[0], BPM[1])?;
            if i > 0 && p.beat <= self.points[i - 1].beat {
                return Err("tempo_map beats must strictly increase".into());
            }
            if p.beat == 0. && p.bpm != self.bpm {
                return Err("tempo_map beat zero must match bpm".into());
            }
            if p.curve == Curve::Ramp && i + 1 == self.points.len() {
                return Err("tempo_map: a ramp requires a following point".into());
            }
        }
        Ok(())
    }

    /// A layer's `lfo_sync_beats` on the uniform time axis. A cycle keeps its
    /// length in written beats, so over each slice it is as many frames longer
    /// or shorter as the slice is: exact at every edge, however long the song.
    /// Where the length slopes, a slice gets the one that turns as often.
    fn synced_lfo(self, layer: &Layer, beats: f64) -> Option<Lane> {
        let value = control::follow(layer, Param::LfoSyncBeats)?;
        Some(Lane {
            param: Param::LfoSyncBeats,
            points: self.lfo_turns(layer, beats, value),
        })
    }

    /// The slices of `synced_lfo`, with cycles of `value` written beats.
    fn lfo_turns(self, layer: &Layer, beats: f64, mut value: impl FnMut(f64) -> f64) -> Vec<Point> {
        let mut edges: Vec<f64> = (0..=(beats * 8.) as usize).map(|i| i as f64 / 8.).collect();
        edges.extend(self.points.iter().map(|p| p.beat));
        let lane = layer.lanes.iter().find(|l| l.param == Param::LfoSyncBeats);
        let gesture = layer
            .gestures
            .iter()
            .find(|g| g.links.iter().any(|l| l.param == Param::LfoSyncBeats));
        edges.extend(lane.into_iter().flat_map(|l| &l.points).map(|p| p.beat));
        edges.extend(gesture.into_iter().flat_map(|g| &g.points).map(|p| p.beat));
        edges.push(beats);
        edges.retain(|&b| b <= beats);
        edges.sort_by(f64::total_cmp);
        edges.dedup();
        let unit = MINUTE / self.bpm;
        edges
            .windows(2)
            .filter_map(|edge| {
                let [from, to] = [edge[0], edge[1]].map(|b| self.frame(b) as f64);
                let length = edge[1] - edge[0];
                let stretch = (to - from) / (unit * length);
                let inside: [f64; 16] =
                    std::array::from_fn(|i| value(edge[0] + length * (i as f64 + 0.5) / 16.));
                let steady = inside.iter().all(|&v| v == inside[0]);
                let turn = if steady || inside.contains(&0.) {
                    inside[8]
                } else {
                    // No shorter than the turns the LFO itself is held to.
                    let least = SHORTEST / (unit * stretch);
                    16. / inside.iter().map(|v| 1. / v.max(least)).sum::<f64>()
                };
                (to > from).then_some(Point {
                    beat: from / unit,
                    value: turn * stretch,
                    curve: control::Curve::Hold,
                    c1: None,
                    c2: None,
                })
            })
            .collect()
    }

    pub(crate) fn variable(self) -> bool {
        self.variable
    }

    pub(crate) fn frames(self, beat: f64) -> f64 {
        if !self.variable() {
            return beat * (MINUTE / self.bpm);
        }
        let mut prev = TempoPoint {
            beat: 0.,
            bpm: self.bpm,
            curve: Curve::Step,
        };
        let mut sum = 0.;
        for &p in self.points {
            let span = beat.min(p.beat) - prev.beat;
            let mut elapsed = span * (MINUTE / prev.bpm);
            if prev.curve == Curve::Ramp {
                // Integral of 1/BPM. ln_1p avoids cancellation on shallow ramps.
                let x = (p.bpm - prev.bpm) / prev.bpm * (span / (p.beat - prev.beat));
                if x != 0. {
                    elapsed *= x.ln_1p() / x;
                }
            }
            sum += elapsed;
            if beat <= p.beat {
                return sum;
            }
            prev = p;
        }
        sum + (beat - prev.beat) * (MINUTE / prev.bpm)
    }

    pub(crate) fn frame(self, beat: f64) -> usize {
        self.frames(beat).round() as usize
    }

    pub(crate) fn beat(self, frame: f64) -> f64 {
        if !self.variable() {
            return frame / (MINUTE / self.bpm);
        }
        let (mut lo, mut hi) = (0., frame * BPM[1] / MINUTE);
        for _ in 0..56 {
            let mid = (lo + hi) / 2.;
            if self.frames(mid) < frame {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        hi
    }

    pub(crate) fn gate(self, start: f64, end: f64) -> (f64, f64) {
        let at_tick = |b| self.frames(f64::from(tick(b)) / f64::from(PPQ));
        (
            self.frames(end) - self.frames(start),
            at_tick(end) - at_tick(start),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_map_terminal_step_is_inert_until_lengthened() {
        let mut p = crate::testing::ensemble();
        p.tempo_map = vec![TempoPoint {
            beat: p.beats,
            bpm: 90.,
            curve: Curve::Step,
        }];
        assert!(matches!(p.scheduled(), Cow::Borrowed(_)));
        let midi = crate::midi::encode(&p).unwrap();
        assert_eq!(crate::midi::decode(&midi).unwrap().tempo_map, p.tempo_map);
        p.beats += 1.;
        assert_eq!(p.clock().frame(p.beats), 384000 + 32000);
        p.beats -= 2.;
        assert!(p.validate().unwrap_err().contains("tempo_map"));
    }

    #[test]
    fn tempo_map_import_discards_terminal_step_when_midi_length_changes() {
        let mut p = crate::testing::ensemble();
        p.beats = 20.;
        p.tempo_map = vec![TempoPoint {
            beat: p.beats,
            bpm: 90.,
            curve: Curve::Step,
        }];
        let midi = crate::midi::encode(&p).unwrap();
        let original = crate::midi::decode(&midi).unwrap();
        assert_eq!(original.tempo_map, p.tempo_map);
        for beats in [19., 20.25, 21.] {
            let mut smf = midly::Smf::parse(&midi).unwrap();
            for track in &mut smf.tracks {
                let (end, events) = track.split_last_mut().unwrap();
                assert_eq!(
                    end.kind,
                    midly::TrackEventKind::Meta(midly::MetaMessage::EndOfTrack)
                );
                let last: u32 = events.iter().map(|e| e.delta.as_int()).sum();
                end.delta = (tick(beats) - last).into();
            }
            let mut bytes = Vec::new();
            smf.write_std(&mut bytes).unwrap();
            let imported = crate::midi::decode(&bytes).unwrap();
            let mut expected = original.clone();
            expected.beats = beats;
            expected.tempo_map.clear();
            assert_eq!(imported, expected);
            assert_eq!(imported.clock().frame(beats), (beats * 24000.) as usize);
        }
    }

    #[test]
    fn tempo_map_long_score_uses_elapsed_limit_not_base_rate() {
        let mut p = crate::testing::ensemble();
        p.bpm = 30.;
        p.tempo_map = vec![TempoPoint {
            beat: 0.1,
            bpm: 300.,
            curve: Curve::Step,
        }];
        // 0.2 seconds at 30 BPM, then 1799 beats in 359.8 seconds.
        p.beats = 1799.1;
        p.validate().unwrap();
        assert_eq!(p.clock().frame(p.beats), 17_280_000);
        assert_eq!(p.scheduled().beats, 180.);
        p.beats += 1. / f64::from(PPQ);
        assert!(p.validate().unwrap_err().contains("360 seconds"));
    }

    #[test]
    fn tempo_map_descending_ramp_and_inverse() {
        let points = [
            TempoPoint {
                beat: 1.,
                bpm: 240.,
                curve: Curve::Ramp,
            },
            TempoPoint {
                beat: 5.,
                bpm: 120.,
                curve: Curve::Step,
            },
        ];
        let clock = Clock::new(120., &points, 8.);
        clock.validate(8.).unwrap();
        assert_eq!(clock.frame(1.), 24000);
        assert_eq!(clock.frame(5.), 90542);
        assert_eq!(clock.frame(6.), 114542);
        for b in [0., 0.5, 1., 1.001, 3., 4.999, 5., 6., 8.] {
            assert!((clock.beat(clock.frames(b)) - b).abs() < 1e-12);
        }
    }

    #[test]
    fn tempo_map_no_rounding_at_segment_boundaries() {
        let points = [
            TempoPoint {
                beat: 0.0001,
                bpm: 240.,
                curve: Curve::Step,
            },
            TempoPoint {
                beat: 0.0003,
                bpm: 120.,
                curve: Curve::Step,
            },
        ];
        let clock = Clock::new(120., &points, 1.);
        // Three 2.4-frame segments, not three 2-frame segments.
        assert_eq!(clock.frame(0.0004), 7);
    }
}
