//! Deterministic diatonic harmony planning over a 48 kHz frame extent.
//!
//! `frames` supplies the frame extent only; no sample data is read. Input spans
//! are already-segmented voiced MIDI notes in ascending order. Each
//! `start..end` is a nonempty half-open frame range within `0..=frames`, and
//! spans may touch but not overlap.
//!
//! Chromatic policy: MIDI numbers carry no spelling. A source outside the
//! configured major/natural-minor pitch classes has no diatonic degree and maps
//! to `None`; it is never snapped or guessed. Surrounding notes still plan
//! normally.
//!
//! `steps` is a signed diatonic distance including octaves (`+7` is an octave
//! up, `-2` a third down). The nominal target is exactly that distance. Its
//! pitch class is folded by octaves in both directions into the inclusive MIDI
//! target range. Candidates are ranked by distance to the prior target (zero
//! when there is no prior), then distance to the nominal pitch, then the lower
//! MIDI number. Any positive frame gap or skipped note clears the prior.

/// Maximum accepted note spans. Larger inputs are rejected before scanning or
/// allocating per-note output.
pub(crate) const MAX_HARMONY_NOTES: usize = 8_192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HarmonyMode {
    Major,
    NaturalMinor,
}

impl HarmonyMode {
    fn intervals(self) -> [i64; 7] {
        match self {
            Self::Major => [0, 2, 4, 5, 7, 9, 11],
            Self::NaturalMinor => [0, 2, 3, 5, 7, 8, 10],
        }
    }
}

/// Scale and target-range settings for one harmony pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HarmonyConfig {
    /// Tonic pitch class, 0 (C) through 11 (B).
    pub(crate) tonic: u8,
    pub(crate) mode: HarmonyMode,
    /// Signed diatonic steps; multiples of seven change register.
    pub(crate) steps: i32,
    /// Inclusive MIDI bounds for each emitted harmony note.
    pub(crate) min_midi: u8,
    pub(crate) max_midi: u8,
}

/// One voiced source note as a half-open range of 48 kHz frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoteSpan {
    pub(crate) midi: u8,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Structural failure; per-note impossibility is represented by `None` instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HarmonyError {
    InvalidTonic(u8),
    InvalidTargetRange {
        min: u8,
        max: u8,
    },
    TooManyNotes {
        count: usize,
        max: usize,
    },
    InvalidNote {
        index: usize,
        midi: u8,
    },
    EmptySpan {
        index: usize,
    },
    OutOfBounds {
        index: usize,
        end: usize,
        frames: usize,
    },
    UnsortedOrOverlapping {
        index: usize,
    },
}

/// Plans one target per source span, preserving input alignment.
///
/// `Ok(plan)` has `plan.len() == spans.len()`. A `None` entry means the source
/// is chromatic or no octave placement of the nominal pitch lies inside the
/// inclusive target range. Invalid configuration or spans return an error
/// rather than a partial plan. At most [`MAX_HARMONY_NOTES`] spans are accepted.
pub(crate) fn plan_harmony(
    frames: usize,
    spans: &[NoteSpan],
    config: HarmonyConfig,
) -> Result<Vec<Option<u8>>, HarmonyError> {
    validate_config(config)?;
    if spans.len() > MAX_HARMONY_NOTES {
        return Err(HarmonyError::TooManyNotes {
            count: spans.len(),
            max: MAX_HARMONY_NOTES,
        });
    }

    let scale = config.mode.intervals();
    let min_midi = i64::from(config.min_midi);
    let max_midi = i64::from(config.max_midi);
    let mut targets = Vec::with_capacity(spans.len());
    let mut previous_end = 0;
    let mut last_target = None;

    for (index, span) in spans.iter().enumerate() {
        if span.midi > 127 {
            return Err(HarmonyError::InvalidNote {
                index,
                midi: span.midi,
            });
        }
        if span.start >= span.end {
            return Err(HarmonyError::EmptySpan { index });
        }
        if span.end > frames {
            return Err(HarmonyError::OutOfBounds {
                index,
                end: span.end,
                frames,
            });
        }
        if index > 0 && span.start < previous_end {
            return Err(HarmonyError::UnsortedOrOverlapping { index });
        }
        if index > 0 && span.start > previous_end {
            last_target = None;
        }
        previous_end = span.end;

        last_target = source_degree(span.midi, config.tonic, scale).and_then(|degree| {
            let nominal = pitch(degree + i64::from(config.steps), config.tonic, scale);
            choose_target(nominal, min_midi, max_midi, last_target)
        });
        targets.push(last_target);
    }
    Ok(targets)
}

fn validate_config(config: HarmonyConfig) -> Result<(), HarmonyError> {
    if config.tonic > 11 {
        return Err(HarmonyError::InvalidTonic(config.tonic));
    }
    if config.min_midi > config.max_midi || config.min_midi > 127 || config.max_midi > 127 {
        return Err(HarmonyError::InvalidTargetRange {
            min: config.min_midi,
            max: config.max_midi,
        });
    }
    Ok(())
}

/// Absolute diatonic index within `scale`; `None` for a chromatic source.
fn source_degree(midi: u8, tonic: u8, scale: [i64; 7]) -> Option<i64> {
    let relative = i64::from(midi) - i64::from(tonic);
    let octave = relative.div_euclid(12);
    let chroma = relative.rem_euclid(12);
    let degree = scale.iter().position(|&interval| interval == chroma)?;
    Some(octave * 7 + degree as i64)
}

/// MIDI pitch at an absolute diatonic index; may fall outside 0..=127.
fn pitch(degree: i64, tonic: u8, scale: [i64; 7]) -> i64 {
    let octave = degree.div_euclid(7);
    let step = degree.rem_euclid(7) as usize;
    i64::from(tonic) + scale[step] + 12 * octave
}

/// Chooses the in-range octave placement nearest the prior target, then the
/// nominal pitch, then the lower MIDI number.
fn choose_target(nominal: i64, min_midi: i64, max_midi: i64, previous: Option<u8>) -> Option<u8> {
    let first = min_midi + (nominal - min_midi).rem_euclid(12);
    (first..=max_midi)
        .step_by(12)
        .min_by_key(|&note| {
            let motion = previous.map_or(0, |prior| (note - i64::from(prior)).abs());
            let gap = (note - nominal).abs();
            (motion, gap, note)
        })
        .map(|note| note as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(tonic: u8, mode: HarmonyMode, steps: i32, min_midi: u8, max_midi: u8) -> HarmonyConfig {
        HarmonyConfig {
            tonic,
            mode,
            steps,
            min_midi,
            max_midi,
        }
    }

    fn at(midi: u8, start: usize, end: usize) -> NoteSpan {
        NoteSpan { midi, start, end }
    }

    fn plan(frames: usize, spans: &[NoteSpan], config: HarmonyConfig) -> Vec<Option<u8>> {
        plan_harmony(frames, spans, config).unwrap()
    }

    fn one(midi: u8, config: HarmonyConfig) -> Option<u8> {
        plan(1_024, &[at(midi, 0, 1_024)], config)[0]
    }

    #[test]
    fn thirds_stay_in_key_and_connect_across_an_octave_drop() {
        for (mode, source, thirds) in [
            (
                HarmonyMode::Major,
                [60, 62, 64, 65, 67, 69, 71],
                [64, 65, 67, 69, 71, 72, 74],
            ),
            (
                HarmonyMode::NaturalMinor,
                [60, 62, 63, 65, 67, 68, 70],
                [63, 65, 67, 68, 70, 72, 74],
            ),
        ] {
            for tonic in 0..12 {
                let spans: Vec<_> = source
                    .iter()
                    .enumerate()
                    .map(|(i, &key)| at(key + tonic, i, i + 1))
                    .collect();
                assert_eq!(
                    plan(7, &spans, cfg(tonic, mode, 2, 48, 96)),
                    thirds.map(|key| Some(key + tonic))
                );
            }
        }
        let line = [at(69, 0, 1), at(71, 1, 2), at(60, 2, 3), at(62, 3, 4)];
        assert_eq!(
            plan(4, &line, cfg(0, HarmonyMode::Major, 2, 48, 84)),
            [Some(72), Some(74), Some(76), Some(77)]
        );
    }

    #[test]
    fn major_scale_transposes_in_both_directions_and_octaves() {
        let c_major = |steps: i32| cfg(0, HarmonyMode::Major, steps, 0, 127);
        for (steps, expected) in [
            (0, 60),
            (1, 62),
            (2, 64),
            (6, 71),
            (7, 72),
            (8, 74),
            (14, 84),
            (-1, 59),
            (-2, 57),
            (-7, 48),
            (-8, 47),
        ] {
            assert_eq!(one(60, c_major(steps)), Some(expected), "steps {steps}");
        }
        assert_eq!(one(64, c_major(2)), Some(67));
        assert_eq!(one(71, c_major(1)), Some(72));
        assert_eq!(one(62, cfg(2, HarmonyMode::Major, 2, 0, 127)), Some(66));
        assert_eq!(one(62, cfg(2, HarmonyMode::Major, -2, 0, 127)), Some(59));
    }

    #[test]
    fn natural_minor_uses_minor_degrees_and_wraps_tonic_octaves() {
        let a_minor = |steps: i32| cfg(9, HarmonyMode::NaturalMinor, steps, 0, 127);
        for (steps, expected) in [
            (1, 71),
            (2, 72),
            (4, 76),
            (5, 77),
            (7, 81),
            (-1, 67),
            (-2, 65),
            (-3, 64),
            (-7, 57),
        ] {
            assert_eq!(one(69, a_minor(steps)), Some(expected), "steps {steps}");
        }
        assert_eq!(one(71, a_minor(1)), Some(72));
        assert_eq!(
            one(59, cfg(11, HarmonyMode::NaturalMinor, 2, 0, 127)),
            Some(62)
        );
        assert_eq!(one(61, cfg(11, HarmonyMode::Major, 1, 0, 127)), Some(63));
    }

    #[test]
    fn folds_octaves_both_ways_into_the_range() {
        // Upward steps may fold below the nominal pitch, driven by bounds or prior.
        assert_eq!(one(60, cfg(0, HarmonyMode::Major, 2, 48, 60)), Some(52));
        assert_eq!(
            plan(
                40,
                &[at(53, 0, 10), at(60, 10, 20)],
                cfg(0, HarmonyMode::Major, 2, 0, 127)
            ),
            vec![Some(57), Some(52)]
        );

        // Downward steps may fold above the nominal pitch.
        assert_eq!(one(72, cfg(0, HarmonyMode::Major, -9, 60, 80)), Some(69));
        assert_eq!(
            plan(
                40,
                &[at(84, 0, 10), at(72, 10, 20)],
                cfg(0, HarmonyMode::Major, -9, 0, 127)
            ),
            vec![Some(69), Some(69)]
        );
    }

    #[test]
    fn chooses_nearest_prior_then_nominal_then_lower() {
        let third_up = cfg(0, HarmonyMode::Major, 2, 0, 127);
        // Prior 76 keeps the next target at 76 instead of the nominal 64.
        assert_eq!(
            plan(40, &[at(72, 0, 10), at(60, 10, 20)], third_up),
            vec![Some(76), Some(76)]
        );
        // Prior 72 is four semitones from 76 and eight from the nominal 64.
        assert_eq!(
            plan(40, &[at(69, 0, 10), at(60, 10, 20)], third_up),
            vec![Some(72), Some(76)]
        );
        // Prior 69 is three semitones from 72 and nine from the nominal 60.
        assert_eq!(
            plan(40, &[at(65, 0, 10), at(57, 10, 20)], third_up),
            vec![Some(69), Some(72)]
        );

        // Prior 59 is six semitones from both F candidates; the nominal 65 wins.
        let third_up_major = cfg(0, HarmonyMode::Major, 3, 0, 127);
        assert_eq!(
            plan(40, &[at(53, 0, 10), at(60, 10, 20)], third_up_major),
            vec![Some(59), Some(65)]
        );
    }

    #[test]
    fn gaps_and_skipped_chromatics_clear_the_prior_target() {
        let third_up = cfg(0, HarmonyMode::Major, 2, 0, 127);
        // A one-frame gap clears prior 76 and restores the nominal 64.
        assert_eq!(
            plan(40, &[at(72, 0, 10), at(60, 11, 20)], third_up),
            vec![Some(76), Some(64)]
        );
        // Touching spans stay contiguous.
        assert_eq!(
            plan(40, &[at(72, 0, 10), at(60, 10, 20)], third_up),
            vec![Some(76), Some(76)]
        );

        // Each skipped chromatic clears prior 76; C4 + 2 then lands on nominal E4.
        let spans = [
            at(72, 0, 10),
            at(73, 10, 20),
            at(60, 20, 30),
            at(73, 30, 40),
            at(60, 40, 50),
        ];
        assert_eq!(
            plan(50, &spans, third_up),
            vec![Some(76), None, Some(64), None, Some(64)]
        );

        // Chromatic sources are never snapped, in either mode.
        for midi in [61, 63, 66, 68, 70] {
            assert_eq!(one(midi, third_up), None, "C major {midi}");
            assert_eq!(
                one(midi, cfg(9, HarmonyMode::NaturalMinor, 2, 0, 127)),
                None,
                "A natural minor {midi}"
            );
        }
        assert_eq!(one(0, cfg(11, HarmonyMode::Major, 2, 0, 127)), None);
    }

    #[test]
    fn inclusive_range_and_extreme_values() {
        let major =
            |steps, min_midi, max_midi| cfg(0, HarmonyMode::Major, steps, min_midi, max_midi);
        assert_eq!(one(0, major(0, 0, 0)), Some(0));
        assert_eq!(one(0, major(7, 0, 127)), Some(12));
        assert_eq!(one(115, major(7, 127, 127)), Some(127));
        assert_eq!(one(115, major(8, 127, 127)), None);
        assert_eq!(one(127, major(-7, 115, 115)), Some(115));
        assert_eq!(one(60, major(2, 64, 64)), Some(64));
        assert_eq!(one(60, major(2, 65, 65)), None);
        // Zero steps folds by octave when the source's own octave is out of range.
        assert_eq!(one(60, major(0, 61, 127)), Some(72));
        assert_eq!(one(60, major(9, 48, 70)), Some(64));
        assert_eq!(one(60, major(9, 78, 90)), Some(88));
        assert_eq!(one(72, major(-9, 0, 48)), Some(45));

        // Extreme steps stay in i64 and land on the nearest in-range candidate.
        assert_eq!(one(60, major(i32::MAX, 0, 127)), Some(122));
        assert_eq!(one(60, major(i32::MIN, 0, 127)), Some(9));
        assert_eq!(one(127, major(i32::MAX, 0, 127)), Some(117));
        assert_eq!(one(0, major(i32::MIN, 0, 127)), Some(9));
        assert_eq!(one(60, major(i32::MAX, 63, 73)), None);
    }

    #[test]
    fn rejects_invalid_configuration_and_spans() {
        let valid = cfg(0, HarmonyMode::Major, 2, 0, 127);

        assert_eq!(
            plan_harmony(100, &[], cfg(12, HarmonyMode::Major, 2, 0, 127)),
            Err(HarmonyError::InvalidTonic(12))
        );
        assert_eq!(
            plan_harmony(100, &[], cfg(0, HarmonyMode::Major, 2, 61, 60)),
            Err(HarmonyError::InvalidTargetRange { min: 61, max: 60 })
        );
        assert_eq!(
            plan_harmony(100, &[], cfg(0, HarmonyMode::Major, 2, 0, 128)),
            Err(HarmonyError::InvalidTargetRange { min: 0, max: 128 })
        );
        assert_eq!(
            plan_harmony(100, &[], cfg(0, HarmonyMode::Major, 2, 200, 200)),
            Err(HarmonyError::InvalidTargetRange { min: 200, max: 200 })
        );

        assert_eq!(
            plan_harmony(100, &[at(128, 0, 10)], valid),
            Err(HarmonyError::InvalidNote {
                index: 0,
                midi: 128
            })
        );
        assert_eq!(
            plan_harmony(100, &[at(60, 0, 10), at(200, 10, 20)], valid),
            Err(HarmonyError::InvalidNote {
                index: 1,
                midi: 200
            })
        );
        assert_eq!(
            plan_harmony(100, &[at(60, 10, 10)], valid),
            Err(HarmonyError::EmptySpan { index: 0 })
        );
        assert_eq!(
            plan_harmony(100, &[at(60, 11, 10)], valid),
            Err(HarmonyError::EmptySpan { index: 0 })
        );
        assert_eq!(
            plan_harmony(100, &[at(60, 90, 101)], valid),
            Err(HarmonyError::OutOfBounds {
                index: 0,
                end: 101,
                frames: 100
            })
        );
        assert_eq!(
            plan_harmony(100, &[at(60, 0, 10), at(60, 9, 20)], valid),
            Err(HarmonyError::UnsortedOrOverlapping { index: 1 })
        );
        assert_eq!(
            plan_harmony(100, &[at(60, 20, 30), at(60, 0, 10)], valid),
            Err(HarmonyError::UnsortedOrOverlapping { index: 1 })
        );

        // Touching spans are contiguous; a half-open end may equal the extent.
        assert_eq!(
            plan(
                100,
                &[at(60, 0, 10), at(60, 10, 20), at(60, 20, 100)],
                valid
            ),
            vec![Some(64), Some(64), Some(64)]
        );
        assert!(plan(0, &[], valid).is_empty());
        assert_eq!(
            plan_harmony(0, &[at(60, 0, 1)], valid),
            Err(HarmonyError::OutOfBounds {
                index: 0,
                end: 1,
                frames: 0
            })
        );
    }

    #[test]
    fn caps_note_spans_and_is_repeatable() {
        let valid = cfg(0, HarmonyMode::Major, 1, 0, 127);
        let spans: Vec<_> = (0..MAX_HARMONY_NOTES)
            .map(|frame| at(60, frame, frame + 1))
            .collect();
        let plan = plan(MAX_HARMONY_NOTES, &spans, valid);
        assert_eq!(plan.len(), MAX_HARMONY_NOTES);
        assert!(plan.iter().all(|&target| target == Some(62)));

        let too_many: Vec<_> = (0..=MAX_HARMONY_NOTES)
            .map(|frame| at(60, frame, frame + 1))
            .collect();
        assert_eq!(
            plan_harmony(MAX_HARMONY_NOTES + 1, &too_many, valid),
            Err(HarmonyError::TooManyNotes {
                count: MAX_HARMONY_NOTES + 1,
                max: MAX_HARMONY_NOTES,
            })
        );

        let settings = cfg(0, HarmonyMode::Major, 2, 48, 96);
        let spans = [
            at(72, 0, 100),
            at(73, 100, 200),
            at(60, 200, 300),
            at(69, 300, 400),
            at(60, 405, 500),
        ];
        let first = plan_harmony(500, &spans, settings).unwrap();
        let second = plan_harmony(500, &spans, settings).unwrap();
        assert_eq!(first, second);
        assert_eq!(first, vec![Some(76), None, Some(64), Some(60), Some(64)]);
    }
}
