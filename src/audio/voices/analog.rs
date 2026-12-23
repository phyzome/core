//! Oscillator bank and resonant low-pass shared by poly, velvet and round.
use super::{DT, Layer, Noise, Note, RATE, Stereo, decay, smooth};
use crate::control::{Cursor, Param, Performance};
use crate::model::{FilterMode, OscWave, Synth, Target, Wave};
use std::f32::consts::{PI, TAU};

mod gear;
mod hiss;
mod lfo;
mod modulation;
mod moves;
mod performance;
mod shape;
#[cfg(test)]
mod tests;
#[cfg(test)]
use performance::HELD;
pub(super) use performance::perform;
pub(in crate::audio) use performance::{Scheduler, needs_scheduler};

// Smooth both sides of a ramp's discontinuity over a sample each (polyBLEP).
fn ramp(p: f32, step: f32) -> f32 {
    let x = 2. * p - 1.;
    if p < step {
        x + (1. - p / step).powi(2)
    } else if p > 1. - step {
        x - (1. + (p - 1.) / step).powi(2)
    } else {
        x
    }
}

/// How far an oscillator wanders at most, as a share of its pitch.
const DRIFT: f32 = 0.00135;

#[derive(Clone)]
struct Osc {
    /// In f64, as the gear's clock: in f32 the two drift apart on a long note.
    phase: f64,
    rate: f32,
    offset: f32,
    drift: f32,
    last_edge: Option<(f32, f32)>,
}

impl Osc {
    fn new(random: &mut Noise, drift: f32) -> Self {
        Self {
            phase: f64::from(random.next().abs()),
            rate: 1.57 + 0.95 * random.next(),
            offset: PI * random.next(),
            drift: DRIFT * drift,
            last_edge: None,
        }
    }

    /// One frame on; gives the new phase.
    #[inline(always)]
    fn turn(&mut self, pitch: f32, drift: f32) -> f32 {
        let sway = f64::from(self.drift * drift);
        self.phase = (self.phase + f64::from(pitch) / RATE as f64 * (1. + sway)).fract();
        self.phase as f32
    }

    fn shaped(&mut self, pitch: f32, t: f32, pulse: f32, width: f32, depth: f32) -> f32 {
        let drift = (t * self.rate + self.offset).sin();
        let step = pitch * DT * (1. + self.drift * drift);
        let phase = self.turn(pitch, drift);
        let mut x = ramp(phase, step);
        if pulse != 0. {
            // Subtracting a displaced ramp gives a pulse with no DC term.
            let other = (phase + width + depth * drift).fract();
            // During a PWM sweep the displaced edge can move faster than
            // the carrier, or even backwards. Widen its BLEP independently.
            // Fixed PWM retains the original correction, including its sway.
            let shift = width + depth * drift;
            let speed = match self.last_edge.replace((shift, depth)) {
                Some((prev, d)) if d != depth => (step + (shift - prev)).abs(),
                _ => step,
            };
            x -= pulse * ramp(other, speed);
        }
        if pitch > 3800. {
            let fundamental = -(phase * TAU).sin() * 0.73;
            x += smooth((pitch - 3800.) / 2600.) * (fundamental - x);
        }
        x
    }
}

// Two integrators, trapezoidal rule. Solve the feedback loop within this
// sample so changes in cutoff and damping don't make the resonance unstable.
#[derive(Default, Copy, Clone)]
struct LowPass {
    band: f32,
    low: f32,
}

impl LowPass {
    fn tick(&mut self, input: f32, g: f32, damping: f32) -> f32 {
        let band = (self.band + g * (input - self.low)) / (1. + g * (g + damping));
        let low = self.low + g * band;
        self.band = 2. * band - self.band;
        self.low = 2. * low - self.low;
        low
    }

    // The same step, heard at another output. `tick` leaves the mean of the
    // old and new states at this sample's band, and high is what remains of
    // the input. Damping scales the band to the same peak at any resonance.
    fn pass(&mut self, input: f32, g: f32, damping: f32, mode: FilterMode) -> f32 {
        let before = self.band;
        let low = self.tick(input, g, damping);
        if mode == FilterMode::Low {
            return low;
        }
        let band = damping * 0.5 * (before + self.band);
        if mode == FilterMode::Band {
            band
        } else {
            input - band - low
        }
    }
}

pub(super) fn sound(
    audio: &mut [Stereo],
    cc: &[f32],
    layer: &Layer,
    note: &Note,
    gate: usize,
    seed: u64,
    start: usize,
) {
    let mut controls = Controls::new(layer);
    debug_assert!(!controls.extended, "needs the scheduler");
    let mut voice = Voice::new(note, gate, seed, &controls);
    let cycles = controls.patch.lfo_hz / RATE as f64;
    for (i, frame) in audio.iter_mut().take(gate + controls.amp.tail).enumerate() {
        let phase = (cycles * (start + i) as f64).fract() as f32;
        controls.lfo(phase, controls.patch.lfo_depth as f32);
        voice.tick(frame, i, cc[i], &controls);
    }
}

#[derive(Clone)]
struct Envelope {
    rise: f32,
    decay: f32,
    sustain: f32,
    tail: usize,
}

impl Envelope {
    fn new(attack: f64, decay: f64, sustain: f64, release: f64) -> Self {
        Self {
            rise: attack as f32 * RATE as f32 / 1000.,
            decay: decay as f32 * RATE as f32 / 1000.,
            sustain: sustain as f32,
            tail: (release * RATE as f64 / 1000.).round() as usize,
        }
    }

    /// `tail` is how long the note rings on: see `Voice::tails`.
    fn at(&self, i: usize, gate: usize, tail: usize) -> f32 {
        let held = i.min(gate) as f32;
        let mut level = smooth(held / self.rise);
        if self.sustain < 1. && held > self.rise {
            level = 1. - (1. - self.sustain) * smooth((held - self.rise) / self.decay);
        }
        level * smooth((gate + tail).saturating_sub(i) as f32 / tail as f32)
    }
}

// One set of controls per layer, never a table per score frame.
#[derive(Clone)]
struct Controls {
    patch: Synth,
    p: Performance,
    bass: bool,
    amp: Envelope,
    filter: Envelope,
    tone: f32,
    drive: f32,
    detune: f32,
    inner: f32,
    mass: f32,
    pwm: f32,
    cutoff: Option<f32>,
    damping: Option<f32>,
    pitch_ratio: f32,
    modulation: modulation::Settings,
    /// The modulation envelope.
    contour: Envelope,
    sweep: f32,
    /// See `extended`.
    extended: bool,
    /// Where the pulse edge stands in this frame, how far it sways, and
    /// whether anything but the voice itself has a say in it.
    width: f32,
    sway: f32,
    /// Where the sway is going, when a hand gave it another width or drift.
    sway_to: f32,
    follows: bool,
    /// What the LFOs do to the two sides of each note.
    place: Option<Stereo>,
    /// All that moves the whole layer, and whether each note adds to it.
    moves: moves::Moves,
    routed: bool,
    /// The first LFO's way back after a restart.
    slip: lfo::Slip,
}

// Whether a lane or gesture of the layer writes this param.
fn moved(layer: &Layer, param: Param) -> bool {
    layer.lanes.iter().any(|lane| lane.param == param)
        || layer
            .gestures
            .iter()
            .any(|g| g.links.iter().any(|link| link.param == param))
}

// Whether the layer asks for more than the voice's own oscillators, an operator
// around the filter and one sine or triangle LFO on pitch or filter. Settled
// once for a whole layer, so that one which does not pays nothing for what it
// leaves alone.
fn extended(layer: &Layer) -> bool {
    layer
        .performance
        .is_some_and(|p| moves::routed(&p) || p.mod_filter != 0. || p.noise_level != 0.)
        || layer.synth.is_some_and(|s| {
            s.osc_wave != OscWave::Default
                || s.pulse_width.is_some()
                || moved(layer, Param::PulseWidth)
                || !matches!(s.lfo_wave, Wave::Sine | Wave::Triangle)
                || !matches!(s.lfo_target, Target::Filter | Target::Pitch)
                || s.lfo2_depth != 0.
        })
}

impl Controls {
    fn new(layer: &Layer) -> Self {
        let patch = layer
            .synth
            .or_else(|| Synth::for_voice(&layer.voice))
            .unwrap();
        let p = layer.performance.unwrap_or_default();
        let detune = (patch.detune_cents as f32 / 1200.).exp2();
        // A width that was asked for is exact when nothing drifts. A lane has
        // a value from the first frame, so this can't switch under a note.
        let asked = patch.osc_wave == OscWave::Pulse
            || patch.pulse_width.is_some()
            || moved(layer, Param::PulseWidth);
        let swung = patch.lfo_target == Target::PulseWidth
            && (patch.lfo_depth != 0. || moved(layer, Param::LfoDepth))
            || patch.lfo2_target == Target::PulseWidth && patch.lfo2_depth != 0.;
        let sway = if asked { 0.115 * p.drift as f32 } else { 0.115 };
        let mut controls = Self {
            patch,
            p,
            bass: layer.voice == "round",
            amp: Envelope::new(patch.attack_ms, p.decay_ms, p.sustain, patch.release_ms),
            filter: Envelope::new(
                p.filter_attack_ms,
                p.filter_decay_ms,
                p.filter_sustain,
                p.filter_release_ms,
            ),
            tone: layer.tone as f32,
            drive: patch.drive as f32,
            detune,
            inner: detune.powf(0.37),
            mass: patch.thickness.unwrap_or_default() as f32,
            pwm: patch.pwm.unwrap_or_default() as f32,
            cutoff: None,
            damping: None,
            pitch_ratio: 1.,
            modulation: modulation::Settings::new(&p),
            contour: Envelope::new(
                p.mod_attack_ms,
                p.mod_decay_ms,
                p.mod_sustain,
                p.mod_release_ms,
            ),
            sweep: 1.,
            extended: extended(layer),
            width: 0.,
            sway,
            sway_to: sway,
            follows: asked || swung,
            place: None,
            moves: moves::Moves::NONE,
            routed: moves::routed(&p),
            slip: lfo::Slip::NONE,
        };
        controls.set_filter(None, None);
        controls.set_width(None, 0.);
        controls
    }

    // A lane or gesture wins over the patch's own value; with neither, the
    // voice chooses.
    fn set_filter(&mut self, cutoff: Option<f32>, resonance: Option<f32>) {
        self.cutoff = cutoff.or(self.patch.cutoff_hz.map(|v| v as f32));
        // TPT damping = 1/Q; never approach undamped feedback.
        self.damping = resonance
            .or(self.patch.resonance.map(|v| v as f32))
            .map(|r| 1.6 - 1.35 * r);
    }

    fn tails(&self) -> [usize; 3] {
        [self.amp.tail, self.filter.tail, self.contour.tail]
    }

    // As `set_filter`, and around that value the LFOs swing.
    fn set_width(&mut self, width: Option<f32>, swing: f32) {
        let own = self.patch.own_width() as f32;
        self.width = (width.unwrap_or(own) + swing).clamp(0.05, 0.95);
    }

    // The LFO of a layer that is not `extended`. It writes one ratio and stops:
    // working out both costs every sample an exponential.
    fn lfo(&mut self, p: f32, depth: f32) {
        let value = self.slip.lead(lfo::turning(self.patch.lfo_wave, p)) * depth;
        self.pitch_ratio = 1.;
        if self.patch.lfo_target == Target::Pitch {
            self.pitch_ratio = lfo::pitch(value).exp2();
        } else {
            self.sweep = lfo::cutoff(value).exp2();
        }
    }

    // Both LFOs of an `extended` layer, and its pitch lane. Lanes move only the
    // first one's depth.
    #[inline(never)]
    fn lfos(&mut self, clocks: &[lfo::Clock; 2], depth: f32, seed: u64, cursor: &Cursor) {
        let patch = &self.patch;
        let depth2 = patch.lfo2_depth as f32;
        let mut moves = moves::Moves::NONE;
        for (which, (wave, target, depth)) in [
            (patch.lfo_wave, patch.lfo_target, depth),
            (patch.lfo2_wave, patch.lfo2_target, depth2),
        ]
        .into_iter()
        .enumerate()
        {
            if depth != 0. {
                let mut value = lfo::value(wave, &clocks[which], seed, which);
                if which == 0 {
                    value = self.slip.lead(value);
                }
                moves.add_lfo(target, value, depth);
            }
        }
        if let Some(st) = cursor.get(Param::PitchSemitones) {
            moves.pitch += st / 12.;
        }
        self.set_width(cursor.get(Param::PulseWidth), moves.width);
        self.moves = moves;
        // Notes with moves of their own work these out from the sum.
        if !self.routed {
            self.pitch_ratio = moves.pitch.exp2();
            self.sweep = moves.cutoff.exp2();
            self.place = moves.gains();
        }
    }
}

// Pitch is linear in semitones. A new target interrupts a slide at the
// *current* pitch, not at either endpoint of the previous transition.
#[derive(Clone)]
struct Slide {
    from: f32,
    to: f32,
    start: usize,
    duration: usize,
}

impl Slide {
    fn new(to: f32) -> Self {
        Self {
            from: to,
            to,
            start: 0,
            duration: 0,
        }
    }

    fn at(&self, i: usize) -> f32 {
        if i >= self.start + self.duration {
            self.to
        } else {
            self.from + (self.to - self.from) * ((i - self.start) as f32 / self.duration as f32)
        }
    }

    fn join(&mut self, i: usize, to: f32, duration: usize) {
        if self.to != to {
            self.from = self.at(i);
            self.start = i;
            self.duration = duration;
            self.to = to;
        }
    }
}

const SLEW: usize = RATE * 3 / 1000;

fn frequency(key: f32) -> f32 {
    440. * ((key - 69.) / 12.).exp2()
}

#[derive(Clone)]
struct Voice {
    gate: usize,
    /// The releases of its level, its filter and its modulation. A note that has
    /// been let go keeps the ones it had, or it would stop short or come back.
    tails: [usize; 3],
    held: f32,
    tap: f32,
    key: Slide,
    target_hz: f32,
    tracking: Slide,
    velocity: Slide,
    bank: [Osc; 3],
    pair: [Osc; 2],
    filters: [LowPass; 2],
    polish: [LowPass; 2],
    operator: modulation::Operator,
    gear: gear::Clock,
    noise: Noise,
    lfo: f32,
    phase: f64,
    /// Where the filter stood in the last frame. Only ever read from outside.
    cutoff_hz: f32,
}

impl Voice {
    fn new(note: &Note, gate: usize, seed: u64, c: &Controls) -> Self {
        let mut noise = Noise(seed);
        let drift = c.p.drift as f32;
        let duration = gate as f32 * DT;
        Self {
            gate,
            tails: c.tails(),
            held: smooth((duration - 0.95) / 1.55),
            tap: 1. - smooth((duration - 0.18) / 0.28),
            key: Slide::new(note.key as f32),
            target_hz: frequency(note.key as f32),
            tracking: Slide::new(note.key as f32),
            velocity: Slide::new(note.vel as f32 / 127.),
            // Seed order is part of the sound of the original patches.
            bank: std::array::from_fn(|_| Osc::new(&mut noise, drift)),
            lfo: PI * noise.next(),
            pair: std::array::from_fn(|_| Osc::new(&mut noise, drift)),
            filters: [LowPass::default(); 2],
            polish: [LowPass::default(); 2],
            operator: modulation::Operator::default(),
            gear: gear::Clock::default(),
            noise: hiss::stream(seed),
            phase: 0.,
            cutoff_hz: 0.,
        }
    }

    /// What a note took from the performance when it was struck.
    fn follow(&mut self, was: &Performance, p: &Performance) {
        for osc in self.bank.iter_mut().chain(&mut self.pair) {
            osc.drift = DRIFT * p.drift as f32;
        }
        self.gear.follow(was, p);
    }

    fn join(&mut self, i: usize, note: &Note, glide: usize) {
        self.key.join(i, note.key as f32, glide);
        self.target_hz = frequency(note.key as f32);
        // Don't turn a pitch step into a step in gain, sub level or cutoff.
        self.tracking.join(i, note.key as f32, glide.max(SLEW));
        self.velocity.join(i, note.vel as f32 / 127., SLEW);
    }

    fn tick(&mut self, frame: &mut Stereo, i: usize, m: f32, c: &Controls) {
        self.sample::<false>(frame, i, m, c);
    }

    // `tick` for a layer that is `extended`. Out of line, and `sample` compiled
    // twice, so that its choices cost the others nothing. It is always
    // scheduled, so the scratch frame holds this voice alone.
    #[inline(never)]
    fn tick_extended(&mut self, frame: &mut Stereo, i: usize, m: f32, c: &Controls) {
        self.sample::<true>(frame, i, m, c);
    }

    #[inline(always)]
    fn sample<const EXTENDED: bool>(&mut self, frame: &mut Stereo, i: usize, m: f32, c: &Controls) {
        let t = i as f32 * DT;
        let env = c.amp.at(i, self.gate, self.tails[0]);
        let moves = (EXTENDED && c.routed).then(|| {
            let velocity = self.velocity.at(i);
            c.note_moves(i, self.gate, self.tails, velocity)
        });
        let mut ratio = c.pitch_ratio;
        let mut sweep = c.sweep;
        if let Some(moves) = &moves {
            ratio = moves.pitch.exp2();
            sweep = moves.cutoff.exp2();
        } else if c.p.filter_octaves != 0. {
            sweep *= (c.p.filter_octaves as f32 * c.filter.at(i, self.gate, self.tails[1])).exp2();
        }
        let base = if i < self.key.start + self.key.duration {
            frequency(self.key.at(i))
        } else {
            self.target_hz
        };
        let tracking = if i < self.tracking.start + self.tracking.duration {
            frequency(self.tracking.at(i))
        } else {
            base
        };
        // A full upward bend on MIDI 127 would cross Nyquist. Leave room
        // for detune and scoop; the unbent range never reaches this ceiling.
        let hz = (base * ratio).min(16_000.);
        let tracked = (tracking * ratio).min(16_000.);
        let vel = self.velocity.at(i);
        // Only a set or laned cutoff is tracked: the voice's own follows the key.
        let fixed = c.cutoff.map(|hz| match c.p.cutoff_tracking {
            0. => hz,
            amount => hz * (tracked / frequency(60.)).powf(amount as f32),
        });
        let level = if c.bass { 0.49 } else { 0.32 };
        let tone = c.tone;
        let color = 0.48 * tone + 0.45 * m + 0.07 * vel;
        let gain = level * vel * env;
        let damped = |damping: f32| moves.as_ref().map_or(damping, |of| of.damping(damping));
        // Only scheduled voices have modulation controls. Their scratch frame
        // contains this voice alone; crossfade after its nonlinear processing.
        let mut wet = match &moves {
            Some(moves) => self.operator.bent(hz, &c.modulation, moves.index),
            None => self.operator.tick(hz, &c.modulation),
        };
        let detune = c.detune;
        let drift = c.p.drift as f32;
        let scoop = c.p.scoop as f32;
        let weight = c.p.stack as f32;
        let [mid, left, right] = &mut self.bank;
        let [inner_l, inner_r] = &mut self.pair;
        let filters = &mut self.filters;
        let mode = c.patch.filter_mode;
        let lfo = self.lfo;
        let shape = c.patch.osc_wave;
        let osc = |osc: &mut Osc, pitch, pulse, width, depth| {
            if EXTENDED && (shape != OscWave::Default || c.follows) {
                osc.chosen(shape, pitch, t, pulse, width, depth)
            } else {
                osc.shaped(pitch, t, pulse, width, depth)
            }
        };
        let own = |width| {
            if EXTENDED {
                (c.width, c.sway)
            } else {
                (width, 0.115)
            }
        };
        // The saturator sees the carried filter state. Slew its high-register
        // taper even when the oscillator changes pitch immediately.
        let drive = c.drive * (1. - smooth((tracking - 1250.) / 2800.));
        let warm = |x: f32| x * (1. + 0.46 * drive) / (1. + 1.48 * drive * drive * x * x).sqrt();
        // What the filter takes in: how much of the oscillators, and beside them
        // the operator on its way through and the noise. The oscillators then
        // make room for the operator here and not afterwards, because the noise
        // keeps its level whatever the operator's share.
        let mut feed = None;
        if EXTENDED && (c.p.mod_filter != 0. || c.p.noise_level != 0.) {
            let through = c.p.mod_filter as f32;
            let (mix, sample) = wet.unwrap_or_default();
            let beside = through * sample + c.hiss(i, &mut self.noise);
            feed = Some((1. - mix, beside));
            wet = wet.map(|_| (0., (1. - through) * sample));
        }
        let enter = |source: f32| match feed {
            Some((keep, beside)) if EXTENDED => keep * source + beside,
            _ => source,
        };
        if c.bass {
            // Keep the bottom phase-locked. Drift is confined to the quieter
            // octave above it; no stereo beating or cancellation down low.
            let bite = decay(t, 10.);
            let bend = f64::from(1. + 0.014 * scoop * bite);
            self.phase = (self.phase + f64::from(hz) / RATE as f64 * bend).fract();
            let phase = self.phase as f32;
            let sub = (phase * TAU).sin();
            let (width, depth) = own(0.45);
            let octave = osc(left, hz * 2. * detune, 0.48, width, depth);
            // This pre-filter bandwidth guard follows the actual oscillator.
            let upper = 1. - smooth((hz - 2100.) / 1700.);
            // A chosen shape takes the place of the edge and the octave.
            let above = if EXTENDED && shape != OscWave::Default {
                0.6 * octave
            } else {
                0.44 * ramp(phase, hz * DT) + 0.53 * octave
            };
            let source = 0.98 * sub - upper * above;
            let cutoff =
                fixed.unwrap_or(tracked * 1.6 + 65. + color * color * (700. + 1600. * bite));
            self.cutoff_hz = (cutoff * sweep).clamp(35., 16_000.);
            let g = (PI * DT * self.cutoff_hz).tan();
            let damping = damped(c.damping.unwrap_or(1.39 - 0.43 * color));
            let x = filters[0].pass(enter(source), g, damping, mode);
            let y = gain * warm(x) * (0.88 + 0.12 * bite);
            frame[0] += y;
            frame[1] += y;
        } else if c.patch.thickness.is_some() {
            // A centered moving pulse and two drifting pairs. The narrower
            // pair crosses the outer pair so neither side is always sharp.
            let mass = c.mass;
            let pwm = c.pwm;
            let support = smooth((tracking - 195.) / 110.);
            let inner = c.inner;
            let sway = (0.87 * t + lfo).sin();
            let pitch = hz * (1. + 0.0006 * drift * sway - 0.006 * scoop * decay(t, 29.));
            let (edge, depth) = own(0.49);
            let width = edge + pwm * 0.15 * sway;
            let core = osc(mid, pitch, 0.70, width, pwm * 0.08);
            self.phase = (self.phase + 0.5 * f64::from(pitch) / RATE as f64).fract();
            let center =
                0.92 * core - 0.28 * mass * weight * support * (self.phase as f32 * TAU).sin();
            let outer = [
                osc(left, pitch / detune, 0., edge, depth),
                osc(right, pitch * detune, 0., edge, depth),
            ];
            let inside = [
                osc(inner_l, pitch * inner, 0.43, 1. - width, pwm * 0.07),
                osc(inner_r, pitch / inner, 0.43, 1. - width, pwm * 0.07),
            ];
            let push = 0.14 * decay(t, 5.4) + 0.09 * smooth(t * 0.65);
            let sheen = (color + push + 0.072 * sway).max(0.);
            let cutoff = fixed.unwrap_or(tracked * 1.56 + 90. + 3500. * sheen * sheen) * sweep;
            let first_hz = if c.cutoff.is_some() {
                cutoff.clamp(35., 16_000.)
            } else {
                cutoff.clamp(55., 15_000.)
            };
            self.cutoff_hz = first_hz;
            let g = (PI * DT * first_hz).tan();
            // Following the cutoff, the second low-pass would take away what
            // band and high let through. Left open it still tames aliasing.
            let second_hz = match mode {
                FilterMode::Low => (1.65 * cutoff).clamp(90., 16_000.),
                _ => 16_000.,
            };
            let g2 = (PI * DT * second_hz).tan();
            let damping = damped(c.damping.unwrap_or(1.32 - 0.53 * color));
            for ch in 0..2 {
                let stack = outer[ch] * (0.27 + 0.49 * mass) + inside[ch] * (0.53 * mass);
                let source = center + weight * stack;
                let first = filters[ch].pass(enter(source), g, damping, mode);
                let second = self.polish[ch].tick(warm(first), g2, 1.42);
                frame[ch] += gain * (0.88 + 0.16 * m) * second;
            }
        } else {
            let held = self.held;
            let tap = self.tap;
            let slow_wave = (1.09 * t + lfo).sin();
            let shim = (TAU * 4.3 * t + lfo).sin() * smooth(t * 2.9) * (1. - held);
            let pitch = hz
                * (1. + 0.00065 * drift * slow_wave + 0.0026 * drift * m * shim
                    - 0.008 * scoop * decay(t, 32.));
            let (width, depth) = own(0.45);
            let core = osc(mid, pitch, 0.59 - 0.27 * tone, width, depth);
            let a = osc(left, pitch / detune, 0., width, depth);
            let b = osc(right, pitch * detune, 0., width, depth);
            let center = (0.88 - 0.21 * held) * core;
            let sides = weight * (0.48 + 0.37 * held);
            let bite = decay(t, 6. + 8. * tap) * (1. - held);
            let sheen = color + 0.065 * slow_wave + 0.17 * bite + 0.08 * held * smooth(t * 0.49);
            let cutoff = fixed.unwrap_or(tracked * 1.45 + 105. + 3380. * sheen * sheen);
            self.cutoff_hz = (cutoff * sweep).clamp(35., 16_000.);
            let g = (PI * DT * self.cutoff_hz).tan();
            let damping = damped(c.damping.unwrap_or(1.39 - 0.61 * color));
            let level = gain * (0.85 + 0.19 * m + 0.19 * bite);
            for (ch, osc) in [a, b].into_iter().enumerate() {
                let source = center + sides * osc;
                let filtered = filters[ch].pass(enter(source), g, damping, mode);
                frame[ch] += level * warm(filtered);
            }
        }
        if let Some((mix, sample)) = wet {
            for channel in &mut *frame {
                *channel = (1. - mix) * *channel + gain * sample;
            }
        }
        if c.p.gear_mix > 0. {
            let mix = c.p.gear_mix as f32;
            let pair = gain * self.gear.tick(hz, &c.p);
            for channel in &mut *frame {
                *channel = (1. - mix) * *channel + mix * pair;
            }
        }
        // Last, so that the operator and the gear tone move too.
        if EXTENDED && let Some([left, right]) = moves.map_or(c.place, |of| of.gains()) {
            frame[0] *= left;
            frame[1] *= right;
        }
    }
}

/// Two moving fractional taps on the opposite channel. This is parallel with
/// the dry center; the deeper echo and room still belong to the same stem.
pub(in crate::audio) fn chorus(audio: &mut [Stereo], amount: f32) {
    let mut line = [[0.; 2]; 1024];
    for (i, frame) in audio.iter_mut().enumerate() {
        chorus_tick(&mut line, frame, i, amount);
    }
}

pub(in crate::audio) fn chorus_tick(
    line: &mut [Stereo; 1024],
    frame: &mut Stereo,
    i: usize,
    amount: f32,
) {
    line[i % 1024] = *frame;
    let delays = crate::audio::effects::sweep(i);
    for ch in 0..2 {
        let pos = i + 1024 - delays[ch] as usize;
        let x = line[pos % 1024][1 - ch];
        let y = line[(pos - 1) % 1024][1 - ch];
        frame[ch] += 0.35 * amount * (x + (y - x) * delays[ch].fract());
    }
}
