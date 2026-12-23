//! One bounded clock per attack, carried through legato and release.
use super::{Performance, RATE, smooth};
use std::f64::consts::TAU;

#[derive(Clone, Default)]
pub(super) struct Clock {
    // Integrate in Hz-frames, not rounded cycles/sample. Both rotors
    // return to their starting angles after denominator master turns.
    ticks: f64,
    /// Turns by which the slave is ahead since a hand changed its ratio.
    ahead: f64,
}

impl Clock {
    pub(super) fn phases(&self, p: &Performance) -> (f64, f64) {
        let period = RATE as f64 * f64::from(p.gear_den);
        let master = self.ticks / RATE as f64;
        let slave = self.ticks * f64::from(p.gear_num) / period + p.gear_phase;
        (master, slave + self.ahead)
    }

    /// Another ratio from here on: the slave turns on from where it is.
    pub(super) fn follow(&mut self, was: &Performance, p: &Performance) {
        if (was.gear_num, was.gear_den) != (p.gear_num, p.gear_den) {
            let slave = |p| self.phases(p).1 - p.gear_phase;
            self.ahead = (self.ahead + slave(was) - slave(p)).fract();
        }
    }

    pub(super) fn tick(&mut self, hz: f32, p: &Performance) -> f32 {
        let period = RATE as f64 * f64::from(p.gear_den);
        self.ticks += f64::from(hz);
        if self.ticks >= period {
            self.ticks -= period;
        }
        let (master, slave) = self.phases(p);
        // Taper, never detune or stop the clock, above the passband.
        let linked_hz = f64::from(hz) * f64::from(p.gear_num) / f64::from(p.gear_den);
        let level = smooth((22_000. - linked_hz as f32) / 4000.);
        0.5 * ((TAU * master).sin() as f32 + level * (TAU * slave).sin() as f32)
    }
}
