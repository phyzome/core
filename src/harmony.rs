//! Print a harmony decision as ordinary source-pinned clips, not new DSP state.
use crate::{
    harmony_plan::{HarmonyConfig, HarmonyError, HarmonyMode, NoteSpan, plan_harmony},
    model::{Clip, Project},
    vocal_pitch::{Analysis, analyze, observed_median},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Part {
    layer: String,
    index: usize,
    pub id: String,
    root: u8,
    scale: String,
    interval: i8,
    min_midi: u8,
    max_midi: u8,
    pub gain: f64,
    pub pan: f64,
}

impl Part {
    pub(crate) fn generate(&self, project: &Project) -> Result<Vec<Clip>, String> {
        let source = project
            .layers
            .iter()
            .find(|l| l.id == self.layer)
            .and_then(|l| l.clips.get(self.index))
            .ok_or("harmony requires an existing audio layer and clip index")?;
        if source.reverse
            || source.split_frames.is_some()
            || source.speed != 1.
            || source.stretch != 1.
            || source.pitch != 0.
            || !source.speed_curve.is_empty()
            || !source.stretch_curve.is_empty()
            || !source.pitch_curve.is_empty()
        {
            return Err(
                "harmony requires forward unsplit original timing and pitch or snap".into(),
            );
        }
        let mode = match self.scale.as_str() {
            "major" => HarmonyMode::Major,
            "minor" => HarmonyMode::NaturalMinor,
            _ => return Err("scale must be major or minor".into()),
        };
        if !matches!(self.interval, -15..=-2 | 2..=15) {
            return Err("interval must be a signed second through fifteenth".into());
        }
        if self.root > 11 || self.min_midi > self.max_midi || self.max_midi > 127 {
            return Err("expected root 0..11 and 0 <= min_midi <= max_midi <= 127".into());
        }
        let config = HarmonyConfig {
            tonic: self.root,
            mode,
            steps: i32::from(self.interval - self.interval.signum()),
            min_midi: self.min_midi,
            max_midi: self.max_midi,
        };
        let (start, a, b, _) = source.timed_bounds(project.clock());
        let input = source.samples.get(a..b).ok_or("invalid harmony trim")?;
        let (spans, centers) = voiced(input, &source.correction_cents, analyze(input))?;
        let targets = plan_harmony(input.len(), &spans, config).map_err(|error| match error {
            HarmonyError::TooManyNotes { max, .. } => {
                format!("harmony exceeds {max} notes; select a shorter phrase")
            }
            _ => "cannot plan harmony: invalid note spans or scale settings".into(),
        })?;
        // Share the resolved PCM and discard the full snap map once, not per note.
        let mut template = source.clone();
        template.correction_cents = Vec::new();
        template.beat = None;
        template.beat_offset_frames = None;
        template.fade_in = 0.005;
        template.fade_out = 0.005;
        let mut clips = Vec::new();
        for ((span, center), target) in spans.iter().zip(centers).zip(targets) {
            let Some(target) = target else { continue };
            if clips.len() == 256 {
                return Err("harmony exceeds 256 clips; select a shorter phrase".into());
            }
            let mut clip = template.clone();
            clip.start = Some((start + span.start) as f64 / 48000.);
            clip.from = (a + span.start) as f64 / 48000.;
            clip.to = (a + span.end) as f64 / 48000.;
            clip.pitch = f64::from(target) - f64::from(center);
            if !(-48.0..=48.0).contains(&clip.pitch) {
                return Err("harmony shift exceeds 48 semitones; adjust the range".into());
            }
            clips.push(clip);
        }
        if clips.is_empty() {
            return Err("no supported diatonic notes in the requested range".into());
        }
        Ok(clips)
    }
}

// Segmentation may bridge short gaps. Split again at unsupported cells before
// choosing a degree. Snap influences that choice, but shifts are always from
// the original recording, so we must not apply the correction a second time.
fn voiced(
    input: &[[f32; 2]],
    correction: &[i16],
    track: Analysis,
) -> Result<(Vec<NoteSpan>, Vec<f32>), String> {
    let mut spans = Vec::new();
    let mut centers = Vec::new();
    for note in track.notes {
        let mut raw = Vec::new();
        let mut tuned = Vec::new();
        let mut start = note.start_frame;
        let mut end = start;
        let mut flush = |raw: &mut Vec<f32>, tuned: &mut Vec<f32>, start, end| {
            if raw.len() >= 5 {
                let midi = observed_median(tuned).round();
                if !(0.0..=127.0).contains(&midi) {
                    return Err("harmony source degree outside MIDI 0..127");
                }
                spans.push(NoteSpan {
                    midi: midi as u8,
                    start,
                    end,
                });
                centers.push(observed_median(raw));
            }
            raw.clear();
            tuned.clear();
            Ok(())
        };
        for i in note.start_frame / 480..note.end_frame.div_ceil(480) {
            let cell = track.observations.get(i).ok_or("missing harmony cell")?;
            let left = cell.start_frame.max(note.start_frame);
            end = cell.end_frame.min(note.end_frame);
            let frames = input.get(left..end).ok_or("invalid harmony cell")?;
            let active = cell.midi.filter(|_| {
                cell.confidence >= 0.8
                    && frames
                        .iter()
                        .map(|[l, r]| ((l + r) * 0.5).powi(2))
                        .sum::<f32>()
                        >= 1e-6 * frames.len() as f32
            });
            if let Some(midi) = active {
                raw.push(midi);
                tuned.push(midi + f32::from(correction.get(i).copied().unwrap_or(0)) / 100.);
            } else {
                flush(&mut raw, &mut tuned, start, left)?;
                start = end;
            }
        }
        flush(&mut raw, &mut tuned, start, end)?;
    }
    Ok((spans, centers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vocal_pitch::{Note, Observation};
    use serde_json::json;
    use std::{fs, sync::Arc};

    fn track(cells: usize, midi: f32) -> Analysis {
        Analysis {
            observations: (0..cells)
                .map(|i| Observation {
                    start_frame: i * 480,
                    end_frame: (i + 1) * 480,
                    confidence: 0.8,
                    hz: None,
                    midi: Some(midi),
                    cents: None,
                })
                .collect(),
            notes: vec![Note {
                start_frame: 0,
                end_frame: cells * 480,
                hz: 440.,
                midi,
                cents: 0.,
                confidence: 0.8,
            }],
        }
    }

    #[test]
    fn supported_runs_split_at_quiet_cells_and_flush_partial_notes() {
        let mut input = vec![[0.0011; 2]; 16 * 480];
        for i in [4, 10] {
            input[i * 480..(i + 1) * 480].fill([0.00099; 2]);
        }
        let mut analysis = track(16, 69.);
        analysis.notes[0].end_frame -= 37;
        let (spans, centers) = voiced(&input, &[], analysis).unwrap();
        // Four cells are too short. Both five-cell runs survive.
        assert_eq!(centers, [69., 69.]);
        assert_eq!((spans[0].start, spans[0].end), (5 * 480, 10 * 480));
        assert_eq!((spans[1].start, spans[1].end), (11 * 480, input.len() - 37));
        let mut short = track(16, 69.);
        short.observations.pop();
        assert!(voiced(&input, &[], short).is_err());
        for midi in [-1., 128., f32::NAN] {
            assert!(voiced(&input[5 * 480..10 * 480], &[], track(5, midi)).is_err());
        }
    }

    fn project(to: f64) -> Project {
        let mut p = crate::testing::ensemble();
        let mut layer = crate::new::LayerSpec::harmony("vox".into(), 1., 0.)
            .layer()
            .unwrap();
        layer.clips.push(
            serde_json::from_value(json!({
                "source":"0".repeat(64),"converted":"1".repeat(64),"start":0,"to":to
            }))
            .unwrap(),
        );
        p.layers = vec![layer];
        p
    }

    #[test]
    fn original_speed_harmony_input_cannot_exceed_120_seconds() {
        let mut p = project(120.);
        p.beats = p.bpm * 2.;
        p.validate().unwrap();
        p.layers[0].clips[0].to += 1. / 48000.;
        assert!(p.validate().unwrap_err().contains("fit the score"));
    }

    #[test]
    fn resolve_preserves_score_bytes_and_diatonic_clips_share_pcm() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.json");
        let audio = path.with_extension("audio");
        fs::create_dir(&audio).unwrap();
        let mut pcm = Vec::new();
        for key in [60., 61., 62.] {
            let hz = 440. * 2f32.powf((key - 69.) / 12.);
            for i in 0..14400 {
                let x = (std::f32::consts::TAU * hz * i as f32 / 48000.).sin() * 0.2;
                pcm.extend_from_slice(&x.to_le_bytes());
                pcm.extend_from_slice(&x.to_le_bytes());
            }
            pcm.resize(pcm.len() + 4800 * 8, 0);
        }
        let mut p = project(1.2);
        let clip = &mut p.layers[0].clips[0];
        clip.source = blake3::hash(b"synthetic").to_string();
        clip.converted = blake3::hash(&pcm).to_string();
        fs::write(audio.join(format!("{}.wav", clip.source)), b"synthetic").unwrap();
        fs::write(audio.join(format!("{}.f32", clip.converted)), pcm).unwrap();
        fs::write(
            audio.join(format!("{}.conversion", clip.source)),
            &clip.converted,
        )
        .unwrap();
        let op = json!({"op":"harmony","layer":"vox","index":0,"id":"high","root":0,
            "scale":"major","interval":3,"min_midi":55,"max_midi":76,"gain":0.3,"pan":0.4})
        .to_string();
        assert_eq!(
            crate::edit::apply(&p, &op).unwrap_err(),
            "harmony requires a project file"
        );
        let before = crate::store::serialize(&p).unwrap();
        crate::media::resolve(&path, &mut p).unwrap();
        assert_eq!(crate::store::serialize(&p).unwrap(), before);
        let next = crate::edit::apply_at(&p, &op, Some(&path)).unwrap();
        let clips = &next.layers[1].clips;
        assert_eq!(clips.len(), 2);
        assert!(clips[0].to <= 0.4 && clips[1].from >= 0.7);
        for clip in clips {
            assert!(Arc::ptr_eq(&clip.samples, &next.layers[0].clips[0].samples));
        }
    }
}
