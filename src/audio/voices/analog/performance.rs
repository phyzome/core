//! One time-ordered scheduler for held controls, including during release.
use super::{Controls, Layer, RATE, SLEW, Stereo, Voice, extended, lfo, smooth};
use crate::control::{Cursor, Param, Performance};
use crate::model::Target;

pub(in crate::audio::voices) const HELD: [Param; 16] = [
    Param::ModRatio,
    Param::AmDepth,
    Param::RingMix,
    Param::FmIndex,
    Param::PitchSemitones,
    Param::Tone,
    Param::Drive,
    Param::DetuneCents,
    Param::LfoDepth,
    Param::LfoHz,
    Param::LfoSyncBeats,
    Param::Thickness,
    Param::Pwm,
    Param::CutoffHz,
    Param::Resonance,
    Param::PulseWidth,
];

// Only analog voices have one, and only settings that must be followed frame by
// frame call for it. A layer sent down a plain path instead ignores them
// without any error.
pub(in crate::audio) fn needs_scheduler(layer: &Layer) -> bool {
    let held = |param| HELD.contains(&param);
    matches!(layer.voice.as_str(), "poly" | "round" | "velvet")
        && (layer.performance.is_some()
            || extended(layer)
            || layer.lanes.iter().any(|lane| held(lane.param))
            || layer
                .gestures
                .iter()
                .any(|g| g.links.iter().any(|link| held(link.param))))
}

#[derive(Clone, Copy)]
struct Event {
    at: usize,
    index: usize,
    // Only an attack owns a gate; other events retarget the sounding voice.
    off: Option<usize>,
}

fn events(layer: &Layer, beat: f64, mono: bool) -> Vec<Event> {
    let mut notes: Vec<_> = layer
        .notes
        .iter()
        .enumerate()
        .map(|(index, n)| Event {
            at: (n.beat * beat).round() as usize,
            index,
            off: Some(((n.beat + n.len) * beat).round() as usize),
        })
        .collect();
    notes.sort_by_key(|e| e.at);
    if !mono {
        return notes;
    }

    // Each note is pushed and popped exactly once. The last written onset
    // wins a tie. Ignore covered note-offs; a returning key is not a strike.
    let mut plan: Vec<Event> = Vec::with_capacity(notes.len());
    let mut held = Vec::new();
    let mut notes = notes.into_iter().peekable();
    while let Some(first) = notes.peek() {
        let mut at = first.at;
        let attack = plan.len();
        loop {
            while notes.peek().is_some_and(|n| n.at == at) {
                held.push(notes.next().unwrap());
            }
            while let Some(ending) = held.last_mut() {
                let end = ending.off.unwrap();
                if end > at {
                    break;
                }
                // A covered key can meet the next onset even if the winner
                // doesn't. Check the expiring group as we pop it, not by
                // rescanning the stack. Only repair a half-frame rounding tie.
                if end == at
                    && let Some(next) = notes.peek()
                    && next.at == at + 1
                {
                    let n = &layer.notes[ending.index];
                    let off = n.beat + n.len;
                    let on = layer.notes[next.index].beat;
                    let frame = |b: f64| crate::model::tick_at(b * beat, 1);
                    if on - off <= 4. * f64::EPSILON * on && frame(off) == frame(on) {
                        ending.off = Some(next.at);
                        break;
                    }
                }
                held.pop();
            }
            let Some(winner) = held.last() else { break };
            // A repair of the sounding key extends it without a new event.
            if plan.last().is_none_or(|e| e.index != winner.index) {
                plan.push(Event {
                    at,
                    index: winner.index,
                    off: None,
                });
            }
            at = winner.off.unwrap();
            if let Some(next) = notes.peek() {
                at = at.min(next.at);
            }
        }
        // Gate-dependent poly articulation uses the entire connected span,
        // so splitting a sustained key is indistinguishable from one hold.
        plan[attack].off = Some(at);
    }
    plan
}

#[cfg(test)]
pub(super) fn attack_count(layer: &Layer, beat: f64) -> usize {
    events(layer, beat, layer.performance.is_some_and(|p| p.legato))
        .iter()
        .filter(|event| event.off.is_some())
        .count()
}

#[derive(Clone)]
struct Playing {
    index: usize,
    start: usize,
    stop: usize,
    fade: Option<usize>,
    voice: Voice,
}

pub(in crate::audio::voices) fn perform(
    audio: &mut [Stereo],
    cc: &[f32],
    layer: &Layer,
    beat: f64,
    seed: u64,
    mut cursor: Cursor,
) {
    let mut scheduler = Scheduler::new(layer, beat, seed);
    for (now, frame) in audio.iter_mut().enumerate() {
        cursor.advance();
        scheduler.tick(frame, now, cc[now], layer, &cursor, 0.);
        if scheduler.active.is_empty() && scheduler.events.peek().is_none() {
            break;
        }
    }
}

#[derive(Clone)]
pub(in crate::audio) struct Scheduler {
    c: Controls,
    seed: u64,
    glide: usize,
    events: std::iter::Peekable<std::vec::IntoIter<Event>>,
    active: Vec<Playing>,
    phase: Option<f64>,
    /// The phase of the second LFO, once a hand has changed its rate.
    second: Option<f64>,
    cycles: f64,
    // Followed only for a layer that is `extended`.
    clocks: [lfo::Clock; 2],
    /// Frames per beat, for an LFO in time with the song.
    beat: f64,
}

/// The fastest an LFO turns, in cycles per frame, however it is asked.
const FASTEST: f64 = 30. / RATE as f64;

fn glide(p: &Performance) -> usize {
    (p.glide_ms * RATE as f64 / 1000.).round() as usize
}

impl Scheduler {
    pub(in crate::audio) fn new(layer: &Layer, beat: f64, seed: u64) -> Self {
        let c = Controls::new(layer);
        Self {
            glide: glide(&c.p),
            events: events(layer, beat, c.p.legato).into_iter().peekable(),
            active: Vec::with_capacity(layer.notes.len()),
            cycles: c.patch.lfo_hz / RATE as f64,
            phase: None,
            second: None,
            clocks: [lfo::Clock::START; 2],
            beat,
            c,
            seed,
        }
    }

    /// Takes the synth and the performance the layer has now, from frame `now`
    /// on and for sounding notes too. A jump in some is a jump in level: the
    /// caller moves them in small steps. Allocates nothing.
    pub(in crate::audio) fn follow(&mut self, layer: &Layer, now: usize) {
        let was = std::mem::replace(&mut self.c, Controls::new(layer));
        let c = &mut self.c;
        // Where things stand is not a setting.
        (c.slip, c.moves, c.sweep) = (was.slip, was.moves, was.sweep);
        if now > 0 {
            c.sway = was.sway;
        }
        c.follows |= was.follows;
        c.extended |= was.extended;
        self.glide = glide(&c.p);
        for v in &mut self.active {
            v.voice.follow(&was.p, &c.p);
            if now <= v.start + v.voice.gate {
                v.voice.tails = c.tails();
                if v.fade.is_none() {
                    v.stop = v.start + v.voice.gate + c.amp.tail;
                }
            }
        }
        let turns = |hz: f64| hz / RATE as f64 * now as f64;
        if now > 0 && was.extended && c.patch.lfo2_hz != was.patch.lfo2_hz {
            // From where it is, not from where the new rate would have been.
            let phase = turns(was.patch.lfo2_hz).fract();
            self.second.get_or_insert(phase);
        }
        if now > 0 && c.extended && !was.extended {
            let first = self.phase.unwrap_or(self.cycles * now as f64);
            self.clocks = [first, turns(c.patch.lfo2_hz)].map(lfo::Clock::at);
        }
    }

    /// For an LFO that may have been at rest until now: a pulse it sways must be
    /// rounded by the speed of its edge. Allocates nothing.
    pub(in crate::audio) fn wake_lfo(&mut self) {
        self.c.follows |= self.c.patch.lfo_target == Target::PulseWidth;
    }

    /// The cutoff of the note struck last, of those sounding after the last
    /// tick, and how many octaves of it are the LFOs'.
    pub(in crate::audio) fn filter(&self) -> Option<(f32, f32)> {
        let newest = self.active.iter().max_by_key(|v| v.start)?;
        let octaves = if self.c.extended {
            self.c.moves.cutoff
        } else {
            self.c.sweep.log2()
        };
        Some((newest.voice.cutoff_hz, octaves))
    }

    // Vec::clone retains length but not spare capacity. Restore the bound
    // before the paced loop, even if the snapshot starts in a rest.
    pub(in crate::audio) fn reserve(&mut self, notes: usize) {
        self.active.reserve(notes.saturating_sub(self.active.len()));
    }

    pub(in crate::audio) fn tick(
        &mut self,
        frame: &mut Stereo,
        now: usize,
        cc: f32,
        layer: &Layer,
        cursor: &Cursor,
        tone_offset: f32,
    ) {
        let c = &mut self.c;
        let mono = c.p.legato;
        let events = &mut self.events;
        let active = &mut self.active;
        // The rate during frame n advances n -> n+1, even in a rest. For
        // unautomated rates keep the exact original absolute-time formula.
        let mut lfo = self
            .phase
            .unwrap_or_else(|| (self.cycles * now as f64).fract());
        // Connected notes are one strike, so the LFO runs on through them.
        let restarted = c.p.lfo_restart
            && events
                .peek()
                .is_some_and(|e| e.at == now && e.off.is_some());
        if restarted {
            lfo = c.p.lfo_start.fract();
        }
        // Beats per cycle, when they are asked for, win over the rate in Hz.
        let sync = cursor.get(Param::LfoSyncBeats).filter(|&beats| beats > 0.);
        let step = match (sync, cursor.get(Param::LfoHz)) {
            (Some(beats), _) => Some((1. / (f64::from(beats) * self.beat)).min(FASTEST)),
            (None, Some(hz)) if self.phase.is_some() || hz != c.patch.lfo_hz as f32 => {
                Some(f64::from(hz) / RATE as f64)
            }
            _ if self.phase.is_some() || restarted => Some(self.cycles),
            _ => None,
        };
        if let Some(step) = step {
            self.phase = Some((lfo + step).fract());
        }
        c.slip.advance(restarted, !active.is_empty());
        if c.extended {
            if c.sway != c.sway_to {
                // All of it takes a tenth of a second: the edge moves, no jump.
                let step = 1.15 / RATE as f32;
                c.sway += (c.sway_to - c.sway).clamp(-step, step);
            }
            let step = c.patch.lfo2_hz / RATE as f64;
            let second = match &mut self.second {
                Some(phase) => std::mem::replace(phase, (*phase + step).fract()),
                None => (step * now as f64).fract(),
            };
            if restarted {
                self.clocks[0].restart(lfo);
            } else {
                self.clocks[0].follow(lfo);
            }
            self.clocks[1].follow(second);
        }
        while events.peek().is_some_and(|e| e.at == now) {
            let event = events.next().unwrap();
            let note = &layer.notes[event.index];
            if let Some(off) = event.off {
                if mono && let Some(old) = active.last_mut() {
                    // A new strike after a short gap gets a fresh voice.
                    // De-click the previous release instead of piling up tails.
                    old.fade = Some(now);
                    old.stop = old.stop.min(now + SLEW);
                }
                let seed = super::super::variation(self.seed, note, now, c.p.stable);
                let playing = Playing {
                    index: event.index,
                    start: now,
                    stop: off + c.amp.tail,
                    fade: None,
                    voice: Voice::new(note, off - now, seed, c),
                };
                if mono {
                    active.push(playing);
                } else {
                    // Keep score-order f32 summation even if notes are unsorted.
                    let pos = active.partition_point(|v| v.index < event.index);
                    active.insert(pos, playing);
                }
            } else {
                let current = active.last_mut().unwrap();
                current.voice.join(now - current.start, note, self.glide);
            }
        }
        if active.is_empty() {
            return;
        }
        let depth = cursor
            .get(Param::LfoDepth)
            .unwrap_or(c.patch.lfo_depth as f32);
        if c.extended {
            c.lfos(&self.clocks, depth, self.seed, cursor);
        } else {
            c.lfo(lfo as f32, depth);
            // The ratio was set afresh, even for a filter LFO.
            if let Some(st) = cursor.get(Param::PitchSemitones) {
                c.pitch_ratio *= (st / 12.).exp2();
            }
        }
        c.modulation.update(cursor);
        c.tone = (cursor.get(Param::Tone).unwrap_or(layer.tone as f32) + tone_offset).clamp(0., 1.);
        c.drive = cursor.get(Param::Drive).unwrap_or(c.drive);
        c.pwm = cursor.get(Param::Pwm).unwrap_or(c.pwm);
        c.mass = cursor.get(Param::Thickness).unwrap_or(c.mass);
        if let Some(cents) = cursor.get(Param::DetuneCents) {
            c.detune = (cents / 1200.).exp2();
            c.inner = c.detune.powf(0.37);
        }
        c.set_filter(cursor.get(Param::CutoffHz), cursor.get(Param::Resonance));
        active.retain_mut(|v| {
            let mut sample = [0.; 2];
            if c.extended {
                v.voice.tick_extended(&mut sample, now - v.start, cc, c);
            } else {
                v.voice.tick(&mut sample, now - v.start, cc, c);
            }
            let gain = v
                .fade
                .map_or(1., |at| 1. - smooth((now - at) as f32 / SLEW as f32));
            frame[0] += gain * sample[0];
            frame[1] += gain * sample[1];
            now + 1 < v.stop
        });
    }
}
