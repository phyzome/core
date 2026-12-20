use serde::{Deserialize, Serialize};

// 48_000 frames / 1_000_000 microseconds, reduced to exact integer units.
const UNITS_PER_US: u128 = 6;
const UNITS_PER_FRAME: u128 = 125;

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Clock {
    frame: u64,
    playing: bool,
    last_tick_us: u64,
    carry: u8,
}

pub(super) enum Action {
    Play,
    Pause,
    Position,
    Seek(u64),
}

impl Clock {
    pub(super) fn frame(&self) -> u64 {
        self.frame
    }

    pub(super) fn playing(&self) -> bool {
        self.playing
    }

    pub(super) fn apply(&mut self, action: Action, tick_us: u64, total: u64) -> Result<(), String> {
        if self.frame > total
            || u128::from(self.carry) >= UNITS_PER_FRAME
            || (self.frame == total && (self.playing || self.carry != 0))
        {
            return Err("invalid transport clock state".into());
        }
        let elapsed = tick_us
            .checked_sub(self.last_tick_us)
            .ok_or("transport tick regressed")?;
        if matches!(action, Action::Seek(target) if target > total) {
            return Err("seek exceeds total frames".into());
        }

        // Settle playback before the action, even if a seek arrives after EOF.
        self.last_tick_us = tick_us;
        if self.playing {
            let units = u128::from(elapsed) * UNITS_PER_US + u128::from(self.carry);
            let next = u128::from(self.frame) + units / UNITS_PER_FRAME;
            if next >= u128::from(total) {
                self.frame = total;
                self.carry = 0;
                self.playing = false;
            } else {
                self.frame = next as u64;
                self.carry = (units % UNITS_PER_FRAME) as u8;
            }
        }
        match action {
            Action::Play => self.playing = self.frame < total,
            Action::Pause => self.playing = false,
            Action::Position => {}
            Action::Seek(target) => {
                self.frame = target;
                self.carry = 0;
                self.playing &= target < total;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Clock};

    #[test]
    fn irregular_polling_tracks_exact_time_with_less_than_one_frame_error() {
        let mut clock = Clock::default();
        let total = 2_000_000_000;
        clock.apply(Play, 100, total).unwrap();
        let mut elapsed = 0_u64;
        for step in [1, 20, 33_333, 999_999, 7]
            .into_iter()
            .cycle()
            .take(100_000)
        {
            elapsed += step;
            clock.apply(Position, 100 + elapsed, total).unwrap();
            let ideal = elapsed * 48_000;
            let actual = clock.frame() * 1_000_000;
            assert!(actual <= ideal && ideal - actual < 1_000_000);
        }
        let mut once = Clock::default();
        once.apply(Play, 100, total).unwrap();
        once.apply(Position, 100 + elapsed, total).unwrap();
        assert_eq!(clock, once);
    }

    #[test]
    fn pause_retains_subframe_time_but_seek_discards_it() {
        let mut clock = Clock::default();
        clock.apply(Play, 0, 100).unwrap();
        clock.apply(Pause, 20, 100).unwrap();
        clock.apply(Position, 999, 100).unwrap();
        assert_eq!((clock.frame(), clock.playing()), (0, false));
        clock.apply(Play, 999, 100).unwrap();
        clock.apply(Position, 1000, 100).unwrap();
        assert_eq!(clock.frame(), 1);
        clock.apply(Seek(42), 1020, 100).unwrap();
        clock.apply(Position, 1021, 100).unwrap();
        assert_eq!((clock.frame(), clock.playing()), (42, true));
    }

    #[test]
    fn maximum_tick_and_frame_clamp_without_overflow() {
        let mut clock = Clock::default();
        clock.apply(Seek(u64::MAX - 1), 0, u64::MAX).unwrap();
        clock.apply(Play, 0, u64::MAX).unwrap();
        clock.apply(Position, u64::MAX, u64::MAX).unwrap();
        clock.apply(Play, u64::MAX, u64::MAX).unwrap();
        assert_eq!(
            (clock.frame(), clock.playing(), clock.carry),
            (u64::MAX, false, 0)
        );
    }

    #[test]
    fn seeking_to_or_back_from_eof_stays_stopped() {
        let mut clock = Clock::default();
        clock.apply(Play, 0, 1).unwrap();
        clock.apply(Seek(0), 21, 1).unwrap();
        assert!(!clock.playing());
        clock.apply(Play, 21, 1).unwrap();
        clock.apply(Seek(1), 21, 1).unwrap();
        assert!(!clock.playing());
    }

    #[test]
    fn refused_requests_do_not_advance_the_clock() {
        let mut clock = Clock::default();
        clock.apply(Play, 10, 100).unwrap();
        assert!(clock.apply(Pause, 9, 100).is_err());
        assert!(clock.apply(Seek(101), 500, 100).is_err());
        clock.apply(Position, 31, 100).unwrap();
        assert_eq!((clock.frame(), clock.playing()), (1, true));
    }

    #[test]
    fn invalid_saved_state_cannot_be_repaired_by_seeking() {
        for (frame, playing, carry) in [
            (11, false, 0),
            (10, true, 0),
            (10, false, 1),
            (0, false, 125),
        ] {
            let mut clock = Clock {
                frame,
                playing,
                carry,
                last_tick_us: 0,
            };
            assert!(clock.apply(Seek(0), 0, 10).is_err());
        }
    }
}
