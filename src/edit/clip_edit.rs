use crate::model::{Clip, MotionPoint, object, objects, present};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_CLIPS: usize = crate::model::MAX_LAYER_CLIPS;

fn curve<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<MotionPoint>>, D::Error> {
    objects(d).map(Some)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ClipEdit {
    Add {
        #[serde(deserialize_with = "object")]
        clip: Clip,
    },
    Remove {
        index: usize,
    },
    Move {
        index: usize,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        start: Option<f64>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        beat: Option<f64>,
    },
    Trim {
        index: usize,
        from: f64,
        to: f64,
    },
    Split {
        index: usize,
        at: f64,
    },
    Repeat {
        index: usize,
        count: usize,
    },
    Set {
        index: usize,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        pitch: Option<f64>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        formant_preservation: Option<f64>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        stretch: Option<f64>,
        #[serde(
            default,
            deserialize_with = "curve",
            skip_serializing_if = "Option::is_none"
        )]
        speed_curve: Option<Vec<MotionPoint>>,
        #[serde(
            default,
            deserialize_with = "curve",
            skip_serializing_if = "Option::is_none"
        )]
        pitch_curve: Option<Vec<MotionPoint>>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        correction_cents: Option<Vec<i16>>,
        #[serde(
            default,
            deserialize_with = "curve",
            skip_serializing_if = "Option::is_none"
        )]
        stretch_curve: Option<Vec<MotionPoint>>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        gain: Option<f64>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        fade_in: Option<f64>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        fade_out: Option<f64>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        speed: Option<f64>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        reverse: Option<bool>,
    },
}

fn room(len: usize, extra: usize) -> Result<(), String> {
    if extra > MAX_CLIPS.saturating_sub(len) {
        return Err(format!("A layer can contain at most {MAX_CLIPS} clips"));
    }
    Ok(())
}

fn lookup(clips: &mut [Clip], index: usize) -> Result<&mut Clip, String> {
    clips
        .get_mut(index)
        .ok_or_else(|| format!("Clip index {index} is out of range"))
}

impl ClipEdit {
    pub(crate) fn apply(
        self,
        clips: &mut Vec<Clip>,
        clock: crate::tempo::Clock<'_>,
    ) -> Result<(), String> {
        match self {
            Self::Add { clip } => {
                room(clips.len(), 1)?;
                clips.push(clip);
            }
            Self::Remove { index } => {
                lookup(clips, index)?;
                clips.remove(index);
            }
            Self::Move { index, start, beat } => {
                let clip = lookup(clips, index)?;
                clip.start = start;
                clip.beat = beat;
                clip.beat_offset_frames = None;
            }
            Self::Trim { index, from, to } => {
                let clip = lookup(clips, index)?;
                clip.from = from;
                clip.to = to;
                clip.split_frames = None;
                clip.tape_offset = None;
            }
            Self::Split { index, at } => {
                room(clips.len(), 1)?;
                let left = lookup(clips, index)?;
                let (start, a, b, len) = left.timed_bounds(clock);
                let cut = (at * 48000.).round() as usize;
                if !(start < cut && cut < start + len) {
                    return Err("at: split time must be strictly inside the clip".into());
                }
                let k = cut - start;
                if k as f64 / 48000. < left.fade_in || (len - k) as f64 / 48000. < left.fade_out {
                    return Err("Cannot split inside a clip fade".into());
                }
                let u = k as f64 / len as f64;
                let mut right = left.clone();
                let (end, begin) = if left.transformed() {
                    let x = ((b - a) as f64 * left.advance(u) / left.advance(1.)).round() as usize;
                    (x, x)
                } else {
                    // Keep the interpolation neighbour at the cut. The two
                    // source slices can overlap, but their prints never do.
                    let offset = left.tape_offset.unwrap_or(0);
                    let pos = |i: usize| {
                        (offset + i) as f64 * left.speed - (offset as f64 * left.speed).floor()
                    };
                    right.tape_offset = Some(offset + k);
                    let begin = pos(k).floor() as usize;
                    let end = (pos(k - 1).ceil() as usize + 1).max(begin).min(b - a);
                    (end, begin)
                };
                if end == 0 || begin >= b - a {
                    return Err("Split would create an empty source interval".into());
                }
                left.split_motion(&mut right, u);
                if left.reverse {
                    left.from = (b - end) as f64 / 48000.;
                    right.to = (b - begin) as f64 / 48000.;
                } else {
                    left.to = (a + end) as f64 / 48000.;
                    right.from = (a + begin) as f64 / 48000.;
                }
                left.split_frames = Some(k);
                right.split_frames = Some(len - k);
                left.fade_out = 0.0;
                right.fade_in = 0.0;
                if right.beat.is_some() {
                    right.beat_offset_frames = Some(right.beat_offset_frames.unwrap_or(0) + k);
                } else {
                    right.start = Some(cut as f64 / 48000.);
                    right.beat = None;
                }
                clips.insert(index + 1, right);
            }
            Self::Repeat { index, count } => {
                if !(1..=255).contains(&count) {
                    return Err("Clip repeat count must be between 1 and 255".into());
                }
                room(clips.len(), count)?;
                let original = lookup(clips, index)?.clone();
                let (start, _, _, duration) = original.timed_bounds(clock);
                for n in 1..=count {
                    let mut copy = original.clone();
                    if copy.beat.is_some() {
                        let offset = copy.beat_offset_frames.unwrap_or(0);
                        copy.beat_offset_frames = Some(offset + duration * n);
                    } else {
                        copy.start = Some((start + duration * n) as f64 / 48000.);
                        copy.beat = None;
                    }
                    clips.insert(index + n, copy);
                }
            }
            Self::Set {
                index,
                pitch,
                formant_preservation,
                stretch,
                speed_curve,
                pitch_curve,
                correction_cents,
                stretch_curve,
                gain,
                fade_in,
                fade_out,
                speed,
                reverse,
            } => {
                let clip = lookup(clips, index)?;
                if gain.is_none()
                    && fade_in.is_none()
                    && fade_out.is_none()
                    && speed.is_none()
                    && reverse.is_none()
                    && pitch.is_none()
                    && formant_preservation.is_none()
                    && stretch.is_none()
                    && speed_curve.is_none()
                    && pitch_curve.is_none()
                    && correction_cents.is_none()
                    && stretch_curve.is_none()
                {
                    return Err("Clip set requires at least one property".into());
                }
                if speed.is_some()
                    || stretch.is_some()
                    || speed_curve.is_some()
                    || stretch_curve.is_some()
                    || (!clip.transformed()
                        && (pitch.is_some() || pitch_curve.is_some() || reverse.is_some()))
                {
                    if let Some(len) = clip.split_frames.filter(|_| !clip.transformed()) {
                        // Drop interpolation lookahead before restarting a tape
                        // clock. Use the same floor boundary as the next slice.
                        let offset = clip.tape_offset.unwrap_or(0);
                        let boundary = ((offset + len) as f64 * clip.speed).floor()
                            - (offset as f64 * clip.speed).floor();
                        let (_, a, b, _) = clip.timed_bounds(clock);
                        let keep = (boundary as usize).clamp(1, b - a);
                        if clip.reverse {
                            clip.from = (b - keep) as f64 / 48000.;
                        } else {
                            clip.to = (a + keep) as f64 / 48000.;
                        }
                    }
                    clip.split_frames = None;
                    clip.tape_offset = None;
                }
                if let Some(value) = gain {
                    clip.gain = value;
                }
                if let Some(value) = pitch {
                    clip.pitch = value;
                }
                if let Some(value) = formant_preservation {
                    clip.formant_preservation = value;
                }
                if let Some(value) = stretch {
                    clip.stretch = value;
                }
                if let Some(value) = speed_curve {
                    clip.speed_curve = value;
                }
                if let Some(value) = pitch_curve {
                    clip.pitch_curve = value;
                }
                if let Some(value) = correction_cents {
                    clip.correction_cents = value;
                }
                if let Some(value) = stretch_curve {
                    clip.stretch_curve = value;
                }
                if let Some(value) = fade_in {
                    clip.fade_in = value;
                }
                if let Some(value) = fade_out {
                    clip.fade_out = value;
                }
                if let Some(value) = speed {
                    clip.speed = value;
                }
                if let Some(value) = reverse {
                    clip.reverse = value;
                }
            }
        }
        Ok(())
    }
}
