//! Advisory only. Track writes during validation, then check the winning
//! writers against the final score, not transient states of the batch.
use super::{Edit, Layer, Param, Project};
use crate::model::{self, OscWave};
use crate::switches::{self, Effect};

#[derive(PartialEq)]
enum Source {
    Base,
    Lane,
    Gesture(String),
    Automation,
    Performance,
    /// A `set` that may have removed the cutoff `cutoff_tracking` follows.
    CutoffCleared,
    /// A write after which `pulse_width` may be asked for and never heard.
    Width,
    /// A write to either half of the bed's resonance: the amount, or the
    /// low-pass it peaks at.
    Bed,
    /// A tempo that an LFO timed in beats now has to follow.
    Tempo,
    /// A duck with a length, which counts from notes and clips.
    Strikes,
    /// A duck that may fall too fast for a low tone.
    Ticks,
}

pub(super) struct Target {
    layer: String,
    source: Source,
    param: &'static str,
    db: bool,
}

/// The one `Target` a `set` of this param makes (`gain_db` writes `gain`);
/// `None` for a name `Param::ALL` does not know (an unknown parameter,
/// caught elsewhere).
fn set_target(layer: &str, param: &str) -> Option<Target> {
    let target = |source, param| Target {
        layer: layer.to_owned(),
        source,
        param,
        db: false,
    };
    if param == "gain_db" {
        return Some(Target {
            db: true,
            ..target(Source::Base, "gain")
        });
    }
    if let Some(p) = Param::lane_only(param) {
        return Some(target(Source::Lane, p.id()));
    }
    // The second LFO has no lane, and so no `Param`.
    if param == "lfo2_depth" {
        return Some(target(Source::Base, "lfo2_depth"));
    }
    Param::ALL
        .iter()
        .find(|p| p.id() == param)
        .map(|p| target(Source::Base, p.id()))
}

pub(super) fn targets(edit: &Edit) -> Vec<Target> {
    let mut all = written(edit);
    let cleared: Vec<Target> = all
        .iter()
        .filter(|t| t.param == "cutoff_hz" && t.source == Source::Base)
        .map(|t| Target {
            layer: t.layer.clone(),
            source: Source::CutoffCleared,
            param: "cutoff_tracking",
            db: false,
        })
        .collect();
    all.extend(cleared);
    // Any write here can leave a width idle; `changed` tells whether it did.
    if let Edit::Set(super::SetOp { layer, .. })
    | Edit::Lane { layer, .. }
    | Edit::Gesture { layer, .. } = edit
    {
        all.push(Target {
            layer: layer.clone(),
            source: Source::Width,
            param: "pulse_width",
            db: false,
        });
    }
    // Removing the low-pass leaves its resonance idle as well.
    if let Edit::Set(super::SetOp { layer, .. })
    | Edit::Lane { layer, .. }
    | Edit::RemoveLane { layer, .. }
    | Edit::Gesture { layer, .. }
    | Edit::RemoveGesture { layer, .. } = edit
    {
        all.retain(|t| t.param != "noise_resonance");
        all.push(Target {
            layer: layer.clone(),
            source: Source::Bed,
            param: "noise_resonance",
            db: false,
        });
    }
    all
}

fn written(edit: &Edit) -> Vec<Target> {
    let target = |layer: &String, source, param| Target {
        layer: layer.clone(),
        source,
        param,
        db: false,
    };
    match edit {
        // Each entry of `values` is its own target, as if it were a
        // separate `set`; a malformed op (caught before this matters) has
        // no entries to report.
        Edit::Set(super::SetOp {
            layer,
            values: Some(super::ValuesInput::Object(entries)),
            ..
        }) => entries
            .iter()
            .filter_map(|(param, _)| set_target(layer, param))
            .collect(),
        Edit::Set(super::SetOp {
            layer,
            param: Some(param),
            ..
        }) => set_target(layer, param).into_iter().collect(),
        Edit::Set(_) => vec![],
        Edit::Lane { layer, lane } => vec![target(layer, Source::Lane, lane.param.id())],
        Edit::Gesture { layer, gesture } => gesture
            .links
            .iter()
            .map(|link| target(layer, Source::Gesture(gesture.id.clone()), link.param.id()))
            .collect(),
        Edit::Automation { layer, .. } => vec![target(layer, Source::Automation, "cc1")],
        Edit::Performance { layer, performance } if performance.cutoff_tracking != 0. => {
            vec![target(layer, Source::Performance, "cutoff_tracking")]
        }
        Edit::Duck { layer, .. } => vec![
            target(layer, Source::Strikes, "length_ms"),
            target(layer, Source::Ticks, "attack_ms"),
        ],
        _ => vec![],
    }
}

fn layer<'a>(project: &'a Project, id: &str) -> Option<&'a Layer> {
    project.layers.iter().find(|l| l.id == id)
}

// Exclude pan and lfo_hz even with native writers: effects::Finish can
// still use the f64 static pan, and analog::Scheduler can still use its
// absolute-time LFO clock when the writer matches the base rate.
fn fixed(l: &Layer, param: &str) -> Option<f64> {
    Some(match param {
        "gain" => l.gain,
        "width" => l.width,
        "tone" => l.tone,
        "drive" => l.synth?.drive,
        "detune_cents" => l.synth?.detune_cents,
        "lfo_depth" => l.synth?.lfo_depth,
        "lfo2_depth" => l.synth?.lfo2_depth,
        "thickness" => l.synth?.thickness?,
        "pwm" => l.synth?.pwm?,
        "cutoff_hz" => l.synth?.cutoff_hz?,
        "resonance" => l.synth?.resonance?,
        "pulse_width" => l.synth?.pulse_width?,
        "noise" => l.drum?.noise,
        "strike" => l.drum?.strike,
        "body" => l.drum?.body,
        "tune_semitones" => l.drum?.tune_semitones,
        "damping" => l.drum?.damping,
        "decay_ms" => l.drum?.decay_ms,
        _ => return None,
    })
}

fn lane<'a>(l: &'a Layer, param: &str) -> Option<&'a super::Lane> {
    l.lanes.iter().find(|a| a.param.id() == param)
}

fn link<'a>(l: &'a Layer, param: &str) -> Option<(&'a super::Gesture, &'a crate::control::Link)> {
    l.gestures.iter().find_map(|g| {
        g.links
            .iter()
            .find(|a| a.param.id() == param)
            .map(|a| (g, a))
    })
}

// What moves a pulse width that the chosen shape has no edge to show: the set
// value, a lane or gesture, and the depth of each LFO aimed at it.
fn idle_width(l: &Layer) -> Option<impl PartialEq + '_> {
    let synth = l.synth?;
    if matches!(synth.osc_wave, OscWave::Default | OscWave::Pulse) {
        return None;
    }
    let lfo = |target, depth: f64, lane_of: Option<&str>| {
        (target == model::Target::PulseWidth
            && (depth != 0.
                || lane_of.is_some_and(|p| lane(l, p).is_some() || link(l, p).is_some())))
        .then_some(depth)
    };
    let ways = (
        synth.pulse_width,
        writer(l, "pulse_width"),
        lfo(synth.lfo_target, synth.lfo_depth, Some("lfo_depth")),
        lfo(synth.lfo2_target, synth.lfo2_depth, None),
    );
    (ways != (None, (None, None), None, None)).then_some((synth.osc_wave, ways))
}

// What drives a parameter, without a gesture's other links.
fn writer<'a>(
    l: &'a Layer,
    param: &str,
) -> (
    Option<&'a super::Lane>,
    Option<(&'a [crate::control::Point], &'a crate::control::Link)>,
) {
    let link = link(l, param).map(|(g, a)| (&g.points[..], a));
    (lane(l, param), link)
}

// The highest value a lane or gesture reaches: both stay between their anchors.
fn peak(l: &Layer, param: &str) -> Option<f64> {
    if let Some(a) = lane(l, param) {
        return Some(a.points.iter().map(|p| p.value).fold(0., f64::max));
    }
    let (g, a) = link(l, param)?;
    let values = g.points.iter().map(|p| a.from + (a.to - a.from) * p.value);
    Some(values.fold(0., f64::max))
}

impl Target {
    fn changed(&self, old: Option<&Layer>, new: &Layer) -> bool {
        let p = self.param;
        let tracking = |l: &Layer| l.performance.map_or(0., |p| p.cutoff_tracking);
        match &self.source {
            Source::Tempo => true,
            Source::Ticks => new.duck.is_some() && old.is_none_or(|l| l.duck != new.duck),
            Source::Strikes => {
                new.duck.as_ref().is_some_and(|d| d.length_ms.is_some())
                    && old.is_none_or(|l| l.duck != new.duck)
            }
            // Only beside a sync is the rate in hertz known to be idle.
            Source::Base if p == "lfo_hz" => {
                let hz = |l: &Layer| l.synth.map(|s| s.lfo_hz);
                timed(new) && hz(new) != old.and_then(hz)
            }
            Source::Base => fixed(new, p).is_some_and(|v| Some(v) != old.and_then(|l| fixed(l, p))),
            Source::Automation => old.is_none_or(|l| l.automation != new.automation),
            // Tracking written by the same batch has its own warning.
            Source::CutoffCleared => old.is_some_and(|l| {
                fixed(l, "cutoff_hz").is_some()
                    && fixed(new, "cutoff_hz").is_none()
                    && tracking(new) != 0.
                    && tracking(l) == tracking(new)
            }),
            Source::Width => {
                let now = idle_width(new);
                now.is_some() && now != old.and_then(idle_width)
            }
            Source::Bed => {
                peak(new, p).is_some_and(|v| v > 0.)
                    && peak(new, "noise_lowpass_hz").is_none_or(|v| v == 0.)
                    && old.is_none_or(|l| {
                        [p, "noise_lowpass_hz"]
                            .iter()
                            .any(|p| writer(l, p) != writer(new, p))
                    })
            }
            Source::Performance => tracking(new) != 0. && old.map(tracking) != Some(tracking(new)),
            Source::Lane => lane(new, p).is_some_and(|v| Some(v) != old.and_then(|l| lane(l, p))),
            Source::Gesture(id) => link(new, p).is_some_and(|(g, a)| {
                g.id == *id
                    && old
                        .and_then(|l| link(l, p))
                        .is_none_or(|(b, c)| g.id != b.id || g.points != b.points || a != c)
            }),
        }
    }
}

/// Settings written to an effect that is off, and layers that lost their last
/// sound to a switch: op, layer and effect.
#[derive(Default)]
pub(super) struct Switched {
    unheard: Vec<(usize, String, Effect)>,
    silenced: Vec<(usize, String)>,
}

impl Switched {
    pub(super) fn record(&mut self, index: usize, switch: bool, before: &Project, after: &Project) {
        for new in after.layers.iter().filter(|l| !l.off.is_empty()) {
            let old = layer(before, &new.id);
            if switch {
                if switches::silenced(new) && !old.is_some_and(switches::silenced) {
                    self.silenced.push((index, new.id.clone()));
                }
                continue;
            }
            for effect in switches::unheard(old, new) {
                self.unheard.push((index, new.id.clone(), effect));
            }
        }
    }

    /// What still holds after the whole batch.
    pub(super) fn finish(self, after: &Project) -> Vec<String> {
        let off = |id: &str, e| layer(after, id).is_some_and(|l| l.off.contains(e));
        let unheard = self.unheard.iter().filter(|(_, id, e)| off(id, e)).map(|(i, id, e)| {
            let e = e.id();
            format!(
                r#"op {i} ({id}): {e} is off, so this is kept but not heard; to hear it: {{"op":"effects","layer":"{id}","on":["{e}"]}}"#
            )
        });
        let silent = |id: &str| layer(after, id).is_some_and(switches::silenced);
        let silenced = self.silenced.iter().filter(|(_, id)| silent(id)).map(|(i, id)| {
            format!("op {i} ({id}): dry is 0 and no echo, room or chorus is left on, so the layer is silent")
        });
        unheard.chain(silenced).collect()
    }
}

#[derive(Default)]
pub(super) struct Changes(Vec<(usize, Target)>);

impl Changes {
    pub(super) fn record(
        &mut self,
        index: usize,
        targets: Vec<Target>,
        before: &Project,
        after: &Project,
    ) {
        if after.layers.len() < before.layers.len() {
            self.0.retain(|(_, t)| layer(after, &t.layer).is_some());
        } else if after.layers.len() == before.layers.len() {
            // A voice switch replaces the whole patch, but not mix fields
            // or tone. Never attribute new defaults to a discarded set.
            for (old, new) in before.layers.iter().zip(&after.layers) {
                if old.voice != new.voice {
                    self.0.retain(|(_, t)| {
                        t.layer != old.id
                            || t.source != Source::Base
                            || matches!(t.param, "gain" | "pan" | "width" | "tone")
                    });
                }
            }
        }
        if (before.bpm, &before.tempo_map) != (after.bpm, &after.tempo_map) {
            self.0.retain(|(_, t)| t.source != Source::Tempo);
            self.0.extend(after.layers.iter().map(|l| {
                let target = Target {
                    layer: l.id.clone(),
                    source: Source::Tempo,
                    param: "lfo_sync_beats",
                    db: false,
                };
                (index, target)
            }));
        }
        for t in targets {
            let Some(new) = layer(after, &t.layer) else {
                continue;
            };
            // A sync may still follow in this batch; `finish` looks again.
            let rate = t.param == "lfo_hz" && t.source == Source::Base;
            if rate || t.changed(layer(before, &t.layer), new) {
                self.0.retain(|(_, old)| {
                    old.layer != t.layer || old.param != t.param || old.source != t.source
                });
                self.0.push((index, t));
            }
        }
    }

    pub(super) fn finish(self, before: &Project, after: &Project) -> Vec<String> {
        // A lane written in the same batch speaks for the tempo as well.
        let written: Vec<String> = self
            .0
            .iter()
            .filter(|(_, t)| t.param == "lfo_sync_beats" && t.source != Source::Tempo)
            .filter(|(_, t)| {
                layer(after, &t.layer).is_some_and(|l| t.changed(layer(before, &t.layer), l))
            })
            .map(|(_, t)| t.layer.clone())
            .collect();
        self.0
            .into_iter()
            .filter(|(_, t)| t.source != Source::Tempo || !written.contains(&t.layer))
            .filter_map(|(index, t)| {
                let l = layer(after, &t.layer)?;
                if !t.changed(layer(before, &t.layer), l) {
                    return None;
                }
                let at = format!("op {index} ({})", l.id);
                if t.source == Source::Tempo {
                    let why = hurried(before, after, l).then(|| too_fast(after, l))??;
                    return Some(format!("{at}: {why}"));
                }
                if t.param == "delay_sync_beats" {
                    return delay_sync(after, l).map(|why| format!("{at}: {why}"));
                }
                if t.param == "lfo_sync_beats"
                    && let Some(why) = lfo_sync(after, l)
                {
                    return Some(format!("{at}: {why}"));
                }
                if t.source == Source::Ticks {
                    let (name, soft) = ticks(l)?;
                    return Some(format!(
                        "{at}: {name} below {soft} can tick on notes this low; use {soft} or more"
                    ));
                }
                if t.source == Source::Strikes {
                    return unstruck(after, l).then(|| {
                        format!("{at}: length_ms counts from notes and clips, and no trigger has any; leave it out to duck by sound")
                    });
                }
                if t.source == Source::Width {
                    return Some(format!(
                        "{at}: pulse_width has no effect here; this osc_wave has no pulse edge; choose default or pulse"
                    ));
                }
                let why = reason(l, t.param, t.source == Source::Base)?;
                let name = if t.db { "gain_db" } else { t.param };
                Some(format!("{at}: {name} has no effect here; {why}"))
            })
            .collect()
    }
}

// A varying noise writer can turn on at a later hit. Only warn when
// every mapped anchor is zero; the cursor interpolates between anchors.
fn noise_off(l: &Layer) -> bool {
    if let Some(a) = lane(l, "noise") {
        return a.points.iter().all(|p| p.value == 0.);
    }
    if let Some((g, a)) = link(l, "noise") {
        return g.points.iter().all(|p| match p.value {
            0. => a.from == 0.,
            1. => a.to == 0.,
            _ => a.from == 0. && a.to == 0.,
        });
    }
    l.drum.is_some_and(|d| d.noise == 0.)
}

// At most two decimals, for a message.
fn short(x: f64) -> f64 {
    (x * 100.).round() / 100.
}

// The delay line holds 1.5 seconds, and a synced delay keeps one length
// for the whole score.
fn delay_sync(project: &Project, l: &Layer) -> Option<String> {
    const PARAM: &str = "delay_sync_beats";
    let peak = peak(l, PARAM)?;
    let seconds = peak * 60. / project.bpm;
    let mut why = vec![];
    if seconds > 1.5 {
        why.push(format!(
            "{PARAM} {} is {} seconds at {} BPM, longer than the 1.5 second delay line",
            short(peak),
            short(seconds),
            short(project.bpm)
        ));
    }
    if peak > 0. && !project.tempo_map.is_empty() {
        why.push(format!(
            "{PARAM} follows the base tempo ({} BPM), not tempo_map",
            short(project.bpm)
        ));
    }
    (!why.is_empty()).then(|| why.join("; "))
}

// A fall or return this fast and deep is a tick of its own where a layer has
// little above its low notes to hide it. A duck with a length moves more
// smoothly. Drums, recordings and groups are left to the ear.
fn ticks(l: &Layer) -> Option<(&'static str, f64)> {
    const LOW: u8 = 40;
    let d = l.duck.as_ref()?;
    let soft = if d.length_ms.is_some() { 5. } else { 15. };
    let drum = matches!(
        l.voice.as_str(),
        "kick" | "hat" | "snare" | "thump" | "rim" | "tick" | "audio" | "group"
    );
    if drum || d.drop_db < 6. || l.notes.iter().all(|n| n.key >= LOW) {
        None
    } else if d.attack_ms < soft {
        Some(("attack_ms", soft))
    } else if d.release_ms < soft {
        Some(("release_ms", soft))
    } else {
        None
    }
}

// Triggers that sound but have no start to count a duck's length from.
fn unstruck(project: &Project, l: &Layer) -> bool {
    let Some(duck) = &l.duck else { return false };
    let keys: Vec<_> = duck
        .triggers()
        .filter_map(|id| layer(project, id))
        .collect();
    keys.iter()
        .all(|k| k.notes.is_empty() && k.clips.is_empty())
        && keys.iter().any(|k| k.continuous.is_some())
}

// The lengths an LFO turn is given in beats, and whether each is held.
fn turns(l: &Layer) -> Option<Vec<(f64, bool)>> {
    const PARAM: &str = "lfo_sync_beats";
    let held = |p: &crate::control::Point| p.curve == crate::control::Curve::Hold;
    if let Some(a) = lane(l, PARAM) {
        return Some(a.points.iter().map(|p| (p.value, held(p))).collect());
    }
    let (g, a) = link(l, PARAM)?;
    let value = |p: &crate::control::Point| a.from + (a.to - a.from) * p.value;
    Some(g.points.iter().map(|p| (value(p), held(p))).collect())
}

fn timed(l: &Layer) -> bool {
    turns(l).is_some_and(|t| t.iter().all(|t| t.0 > 0.))
}

// An LFO turns at most as fast as `lfo_hz` allows, and a slope that touches
// zero passes through turns shorter than that.
fn lfo_sync(project: &Project, l: &Layer) -> Option<String> {
    const PARAM: &str = "lfo_sync_beats";
    let turns = turns(l)?;
    if turns
        .windows(2)
        .any(|t| !t[0].1 && (t[0].0 > 0.) != (t[1].0 > 0.))
    {
        return Some(format!(
            "{PARAM} slopes to or from 0, which is off, through its fastest turns; use the hold curve there"
        ));
    }
    too_fast(project, l)
}

fn too_fast(project: &Project, l: &Layer) -> Option<String> {
    const PARAM: &str = "lfo_sync_beats";
    let (_, fastest) = model::limit(model::SYNTH_LIMITS, "lfo_hz");
    let (hz, beats, bpm) = quickest(project, l)?;
    (hz > fastest + 1e-6).then(|| {
        format!(
            "{PARAM} {} is {} Hz at {} BPM; an LFO turns at most {fastest} times a second",
            short(beats),
            short(hz),
            short(bpm)
        )
    })
}

// Where in the song a synced LFO is asked to turn fastest: hertz, the length
// of the turn and the tempo there. Lengths and tempos have their extremes at
// the ends of the stretches between points; look just inside each.
fn quickest(project: &Project, l: &Layer) -> Option<(f64, f64, f64)> {
    let mut length = crate::control::follow(l, Param::LfoSyncBeats)?;
    let clock = project.clock();
    let points = lane(l, "lfo_sync_beats").map(|a| &a.points);
    let points = points.or_else(|| link(l, "lfo_sync_beats").map(|(g, _)| &g.points))?;
    let mut edges = vec![0., project.beats];
    edges.extend(points.iter().map(|p| p.beat));
    edges.extend(project.tempo_map.iter().map(|p| p.beat));
    edges.retain(|&b| b <= project.beats);
    edges.sort_by(f64::total_cmp);
    edges.dedup();
    let mut most: Option<(f64, f64, f64)> = None;
    for edge in edges.windows(2) {
        let step = (edge[1] - edge[0]) / 1000.;
        for at in [0., 250., 500., 750., 999.] {
            let from = edge[0] + at * step;
            let beats = length(from + step / 2.);
            let seconds = (clock.frames(from + step) - clock.frames(from)) / 48_000.;
            let bpm = 60. * step / seconds;
            let hz = bpm / (60. * beats);
            if beats > 0. && most.is_none_or(|m| hz > m.0) {
                most = Some((hz, beats, bpm));
            }
        }
    }
    most
}

// A tempo is told off only for what it made worse, and that can be heard.
fn hurried(before: &Project, after: &Project, l: &Layer) -> bool {
    let rate = |p: &Project| Some(quickest(p, layer(p, &l.id)?)?.0);
    peak(l, "lfo_depth").or(fixed(l, "lfo_depth")) != Some(0.)
        && rate(after) > rate(before).map(|hz| hz + 1e-6)
}

fn reason(l: &Layer, param: &str, base: bool) -> Option<&'static str> {
    if param == "lfo_hz" && timed(l) {
        return Some("lfo_sync_beats times this LFO; change or remove what sets it");
    }
    if base && lane(l, param).is_some() {
        return Some("a lane overrides the fixed value; edit or remove the lane");
    }
    if base && link(l, param).is_some() {
        return Some("a gesture overrides the fixed value; edit or remove the gesture");
    }
    match param {
        "noise_resonance" => {
            Some("noise_lowpass_hz is 0 or absent, so there is nothing to resonate")
        }
        "pass_resonance"
            if ["low_pass_hz", "high_pass_hz"]
                .iter()
                .all(|p| lane(l, p).is_none() && link(l, p).is_none()) =>
        {
            Some("no low_pass_hz or high_pass_hz lane is there to resonate")
        }
        "lfo_sync_beats" if peak(l, "lfo_depth").or(fixed(l, "lfo_depth")) == Some(0.) => {
            Some("lfo_depth is 0, so the LFO it times moves nothing")
        }
        "vowel_sound" if peak(l, "vowel_mix").is_none_or(|v| v == 0.) => {
            Some("no vowel_mix lets it be heard")
        }
        "delay_level" if peak(l, "delay_send").is_none_or(|v| v == 0.) => {
            Some("no delay_send feeds the echo it sets")
        }
        "room_level" if peak(l, "room_send").is_none_or(|v| v == 0.) => {
            Some("no room_send feeds the room it sets")
        }
        "cutoff_hz" | "resonance" if l.continuous.is_some() && l.notes.is_empty() => {
            Some("the continuous bed has no notes; use noise_lowpass_hz or noise_highpass_hz")
        }
        "lfo_depth" | "lfo2_depth"
            if l.continuous.is_some()
                && l.notes.is_empty()
                && peak(l, param).or(fixed(l, param)) != Some(0.) =>
        {
            Some("LFOs move notes, and the continuous bed has none; move it with lanes")
        }
        "body" | "strike" if l.resonators.is_some() => {
            Some("custom resonators replace the pitched bank; edit the modes instead")
        }
        // With a `resonator_key` the bank follows the note, and its tuning.
        "tune_semitones" if l.resonators.is_some() && l.resonator_key.is_none() => {
            Some("custom resonators are tuned only with resonator_key; set it or edit the modes")
        }
        "cutoff_tracking"
            if l.synth.is_none_or(|s| s.cutoff_hz.is_none())
                && lane(l, "cutoff_hz").is_none()
                && link(l, "cutoff_hz").is_none() =>
        {
            Some("no cutoff_hz is set or laned; the voice's own cutoff already follows the key")
        }
        "damping" | "decay_ms" | "tone" | "cc1" if l.resonators.is_some() && noise_off(l) => Some(
            "custom resonators bypass this control with noise off; edit the modes or enable noise",
        ),
        // The operator crossfade replaces the poly voice at full FM, unless the
        // filter, which follows tone, has the operator or noise to pass.
        "tone"
            if l.voice == "poly"
                && l.performance
                    .is_none_or(|p| p.mod_filter == 0. && p.noise_level == 0.)
                && lane(l, "fm_index").is_some_and(|a| a.points.iter().all(|p| p.value >= 1.)) =>
        {
            Some("the fm_index lane keeps the FM mix full; reduce the index below 1")
        }
        _ => None,
    }
}
