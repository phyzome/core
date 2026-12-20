//! Monophonic sung-pitch observations and conservative note spans.
//!
//! The input is 48 kHz stereo frames. Each analysis cell is 10 ms of original
//! frames; a 60 ms window centred on the cell is low-pass filtered, decimated
//! to 12 kHz, and searched for a periodic lag between 65 Hz and 1100 Hz.
//! Candidate periods are accepted only when both the waveform repeats and a
//! direct projection at the candidate fundamental is present. The second check
//! reduces subharmonic ghosts; ambiguous octave pairs can be rejected.
//! Notes are emitted only for sustained voiced regions with a
//! stable new pitch; smooth slides and vibrato stay in one note.
//!
//! `start_frame` and `end_frame` are half-open ranges of the original `samples`
//! indices. `midi` is the continuous MIDI value (69 = A4 = 440 Hz) and `cents`
//! is the deviation from the nearest equal-tempered semitone, in [-50, 50].

use std::f64::consts::{PI, TAU};

const HOP_FRAMES: usize = 480; // 10 ms at 48 kHz
const WINDOW_FRAMES: usize = 2_880; // 60 ms at 48 kHz
const DECIMATE: usize = 4;
const ANALYSIS_RATE: f64 = 12_000.0;
const WINDOW_SAMPLES: usize = WINDOW_FRAMES / DECIMATE; // 720
const MIN_HZ: f64 = 65.0;
const MAX_HZ: f64 = 1_100.0;
const MIN_LAG: usize = 11; // ceil(12000 / 1100)
const MAX_LAG: usize = 185; // nearest lag at 65 Hz
const MATCH_SAMPLES: usize = WINDOW_SAMPLES - MAX_LAG - 1; // include interpolation neighbour

const MIN_RMS: f64 = 0.001;
const CANDIDATE_MAX: f64 = 0.30; // normalised squared difference at a period
const MIN_FUNDAMENTAL_RATIO: f64 = 0.04; // fundamental peak / peak-equivalent RMS
const MIN_CONFIDENCE: f32 = 0.60;
const QUARTER_ACTIVE: f64 = 0.35; // quarter RMS / whole-window RMS

const BRIDGE_GAP: usize = 2; // unvoiced frames an observation region may bridge
const MIN_NOTE_FRAMES: usize = 5; // 50 ms
const SPLIT_SEMITONES: f32 = 0.78; // allow slightly flat semitone steps

// 15-tap Hann-windowed sinc low-pass, cutoff 4.8 kHz at 48 kHz, unity DC gain.
const LOWPASS: [f64; 15] = [
    -0.00000000,
    -0.00161165,
    0.00000000,
    0.01897926,
    0.06438330,
    0.12825011,
    0.18562033,
    0.20875732,
    0.18562033,
    0.12825011,
    0.06438330,
    0.01897926,
    0.00000000,
    -0.00161165,
    -0.00000000,
];

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Analysis {
    pub(crate) observations: Vec<Observation>,
    pub(crate) notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Observation {
    /// First original sample frame covered by this analysis cell.
    pub(crate) start_frame: usize,
    /// One past the last original sample frame covered by this cell.
    pub(crate) end_frame: usize,
    /// Zero when the cell was rejected or nonfinite.
    pub(crate) confidence: f32,
    pub(crate) hz: Option<f32>,
    pub(crate) midi: Option<f32>,
    pub(crate) cents: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Note {
    /// Half-open span in original sample frames.
    pub(crate) start_frame: usize,
    pub(crate) end_frame: usize,
    pub(crate) hz: f32,
    pub(crate) midi: f32,
    pub(crate) cents: f32,
    pub(crate) confidence: f32,
}

#[derive(Clone, Copy)]
struct Pitch {
    hz: f32,
    midi: f32,
    cents: f32,
    confidence: f32,
}

pub(crate) fn analyze(samples: &[[f32; 2]]) -> Analysis {
    if samples.is_empty() {
        return Analysis::default();
    }

    let frame_count = samples.len().div_ceil(HOP_FRAMES);
    let mut pitches = Vec::with_capacity(frame_count);
    let mut window = [0.0; WINDOW_SAMPLES];

    for cell in 0..frame_count {
        let center = (cell * HOP_FRAMES + HOP_FRAMES / 2) as isize;
        let pitch = if extract_window(samples, center, &mut window) {
            estimate_pitch(&window)
        } else {
            None
        };
        pitches.push(pitch);
    }

    despike_octave_jumps(&mut pitches);
    drop_short_runs(&mut pitches);
    let notes = segment_notes(&pitches, samples.len());
    let observations = build_observations(&pitches, samples.len());
    Analysis {
        observations,
        notes,
    }
}

/// Low-pass and decimate a window into a fixed-size workspace. Returns false if
/// input is nonfinite or almost all energy is outside the passband.
fn extract_window(samples: &[[f32; 2]], center: isize, out: &mut [f64; WINDOW_SAMPLES]) -> bool {
    let left = center - (WINDOW_FRAMES / 2) as isize;
    let half_taps = (LOWPASS.len() / 2) as isize;
    let mut input_energy = 0.0;
    let mut filtered_energy = 0.0;

    for (k, slot) in out.iter_mut().enumerate() {
        let pos = left + (k * DECIMATE) as isize;
        let mut acc = 0.0;
        for (tap, &coefficient) in LOWPASS.iter().enumerate() {
            let index = pos + tap as isize - half_taps;
            if index < 0 || index as usize >= samples.len() {
                continue;
            }
            let frame = samples[index as usize];
            if !frame[0].is_finite() || !frame[1].is_finite() {
                return false;
            }
            let mono = 0.5 * (frame[0] as f64 + frame[1] as f64);
            // Count each original frame once, not once per overlapping FIR.
            if (0..DECIMATE as isize).contains(&(index - pos)) {
                input_energy += mono * mono;
            }
            acc += coefficient * mono;
        }
        filtered_energy += acc * acc;
        *slot = acc;
    }
    // A periodic stopband residual can otherwise score as a perfect voice.
    filtered_energy * DECIMATE as f64 >= 0.05 * input_energy
}

fn estimate_pitch(window: &[f64; WINDOW_SAMPLES]) -> Option<Pitch> {
    let mut x = *window;
    let mean = x.iter().sum::<f64>() / WINDOW_SAMPLES as f64;
    for value in &mut x {
        *value -= mean;
    }

    let energy: f64 = x.iter().map(|value| value * value).sum();
    let rms = (energy / WINDOW_SAMPLES as f64).sqrt();
    if !rms.is_finite() || rms < MIN_RMS {
        return None;
    }

    // A window that only clips the edge of a sound is not a reliable pitch
    // frame. Require energy in at least three of its four quarters.
    let quarter = WINDOW_SAMPLES / 4;
    let mut active_quarters = 0;
    for chunk in x.chunks_exact(quarter) {
        let quarter_rms =
            (chunk.iter().map(|value| value * value).sum::<f64>() / quarter as f64).sqrt();
        if quarter_rms >= QUARTER_ACTIVE * rms {
            active_quarters += 1;
        }
    }
    if active_quarters < 3 {
        return None;
    }

    let mut prefix = [0.0; WINDOW_SAMPLES + 1];
    for (i, value) in x.iter().enumerate() {
        prefix[i + 1] = prefix[i] + value * value;
    }

    let energy_head = prefix[MATCH_SAMPLES];
    if energy_head <= f64::EPSILON {
        return None;
    }

    let mut normalized = [1.0; MAX_LAG + 2];
    for lag in MIN_LAG - 1..=MAX_LAG + 1 {
        let mut sum = 0.0;
        for j in 0..MATCH_SAMPLES {
            let delta = x[j] - x[j + lag];
            sum += delta * delta;
        }
        let energy_tail = prefix[lag + MATCH_SAMPLES] - prefix[lag];
        let denominator = energy_head + energy_tail;
        normalized[lag] = if denominator > f64::EPSILON {
            sum / denominator
        } else {
            2.0
        };
    }

    let peak_equivalent_rms = (2.0 * energy / WINDOW_SAMPLES as f64).sqrt();
    // Multiples of a period repeat too. Prefer the shortest supported lag
    // unless a longer one materially improves the interpolated mismatch.
    // A 0.10-amplitude suboctave contributes ~0.020 mismatch at the short
    // period, versus ~0.028 for a 0.12 fundamental under a dominant H2.
    const IMPROVEMENT: f64 = 0.022;
    let mut best = None;
    let mut best_error = f64::INFINITY;
    for lag in MIN_LAG..=MAX_LAG {
        let here = normalized[lag];
        if here > CANDIDATE_MAX || here > normalized[lag - 1] || here > normalized[lag + 1] {
            continue;
        }
        let denominator = normalized[lag - 1] - 2.0 * here + normalized[lag + 1];
        if denominator <= 1e-12 {
            continue;
        }
        let offset = 0.5 * (normalized[lag - 1] - normalized[lag + 1]) / denominator;
        let error = (here - 0.5 * denominator * offset * offset).max(0.0);
        if error + IMPROVEMENT >= best_error {
            continue;
        }
        let period = lag as f64 + offset.clamp(-0.5, 0.5);
        let hz = ANALYSIS_RATE / period;
        if !(MIN_HZ * 0.999..=MAX_HZ * 1.001).contains(&hz) {
            continue;
        }
        let hz = hz.clamp(MIN_HZ, MAX_HZ);
        let amplitude = tone_amplitude(&x, hz);
        let ratio = amplitude / peak_equivalent_rms;
        if !ratio.is_finite() || ratio < MIN_FUNDAMENTAL_RATIO {
            continue;
        }
        let fundamental_quality = (ratio / 0.25).min(1.0);
        let confidence = ((1.0 - error) * (0.55 + 0.45 * fundamental_quality)) as f32;
        if confidence >= MIN_CONFIDENCE {
            best_error = error;
            best = Some(pitch_from_hz(hz, confidence));
        }
    }
    // A nearly pure tone with a weak but resolved suboctave could be H2
    // winning the short-period tie above. Abstain rather than guessing.
    // Do not halve a harmonically rich voice over low interference.
    best.filter(|p| {
        let hz = f64::from(p.hz);
        hz < 2. * MIN_HZ
            || tone_amplitude(&x, hz) < 0.95 * peak_equivalent_rms
            || tone_amplitude(&x, hz * 0.5) < 0.05 * peak_equivalent_rms
    })
}

/// Amplitude of a sinusoid at `hz`, using a Hann-windowed projection of the
/// mean-removed decimated window. A unit-amplitude sine projects to 1.
fn tone_amplitude(x: &[f64; WINDOW_SAMPLES], hz: f64) -> f64 {
    let osc_step = TAU * hz / ANALYSIS_RATE;
    let (osc_sin, osc_cos) = osc_step.sin_cos();
    let (mut sin_n, mut cos_n) = (0.0f64, 1.0f64);

    let hann_step = PI / (WINDOW_SAMPLES - 1) as f64;
    let (hann_sin, hann_cos) = hann_step.sin_cos();
    let (mut h_sin, mut h_cos) = (0.0f64, 1.0f64);

    let (mut real, mut imag, mut weight_sum) = (0.0, 0.0, 0.0);
    for &sample in x {
        let weight = h_sin * h_sin;
        real += sample * weight * cos_n;
        imag -= sample * weight * sin_n;
        weight_sum += weight;

        let next_h_sin = h_sin * hann_cos + h_cos * hann_sin;
        let next_h_cos = h_cos * hann_cos - h_sin * hann_sin;
        h_sin = next_h_sin;
        h_cos = next_h_cos;

        let next_sin = sin_n * osc_cos + cos_n * osc_sin;
        let next_cos = cos_n * osc_cos - sin_n * osc_sin;
        sin_n = next_sin;
        cos_n = next_cos;
    }
    2.0 * (real * real + imag * imag).sqrt() / weight_sum
}

fn pitch_from_hz(hz: f64, confidence: f32) -> Pitch {
    let midi = 69.0 + 12.0 * (hz / 440.0).log2();
    let cents = (midi - midi.round()) * 100.0;
    Pitch {
        hz: hz as f32,
        midi: midi as f32,
        cents: cents as f32,
        confidence,
    }
}

fn pitch_from_midi(midi: f32, confidence: f32) -> Pitch {
    let hz = 440.0 * 2.0f64.powf((midi as f64 - 69.0) / 12.0);
    let cents = (midi - midi.round()) * 100.0;
    Pitch {
        hz: hz as f32,
        midi,
        cents,
        confidence,
    }
}

/// Require nearby support for large jumps, including at partial-window
/// attacks and releases. Never substitute a neighbour's pitch.
fn despike_octave_jumps(pitches: &mut [Option<Pitch>]) {
    let original = pitches.to_vec();
    for i in 0..pitches.len() {
        let Some(current) = pitches[i] else {
            continue;
        };
        let radius = MIN_NOTE_FRAMES - 1;
        let nearby = &original[i.saturating_sub(radius)..(i + radius + 1).min(pitches.len())];
        if nearby
            .iter()
            .flatten()
            .filter(|p| (p.midi - current.midi).abs() < 6.5)
            .count()
            < MIN_NOTE_FRAMES
        {
            pitches[i] = None;
        }
    }
}

/// Group voiced frame indices, bridging only very short unvoiced gaps.
fn voiced_regions(pitches: &[Option<Pitch>]) -> Vec<Vec<usize>> {
    let mut regions = Vec::new();
    let mut current = Vec::new();
    for (index, pitch) in pitches.iter().enumerate() {
        if pitch.is_none() {
            continue;
        }
        if let Some(&last) = current.last()
            && index - last > BRIDGE_GAP + 1
        {
            regions.push(std::mem::take(&mut current));
        }
        current.push(index);
    }
    if !current.is_empty() {
        regions.push(current);
    }
    regions
}

/// Discard voiced blips too short to be a sung note.
fn drop_short_runs(pitches: &mut [Option<Pitch>]) {
    for region in voiced_regions(pitches) {
        if region.len() < MIN_NOTE_FRAMES {
            for index in region {
                pitches[index] = None;
            }
        }
    }
}

pub(crate) fn observed_median(run: &mut [f32]) -> f32 {
    run.sort_by(f32::total_cmp);
    // Averaging two modes can invent a key that was never observed.
    run[(run.len() - 1) / 2]
}

fn close_note(region: &[usize], pitches: &[Option<Pitch>], total_frames: usize) -> Option<Note> {
    if region.len() < MIN_NOTE_FRAMES {
        return None;
    }
    let mut midis = Vec::with_capacity(region.len());
    let mut confidence = 0.0f32;
    for &index in region {
        let pitch = pitches[index]?;
        midis.push(pitch.midi);
        confidence += pitch.confidence;
    }
    let midi = observed_median(&mut midis);
    let confidence = (confidence / region.len() as f32).clamp(0.0, 1.0);
    let note = pitch_from_midi(midi, confidence);
    let start_frame = region[0] * HOP_FRAMES;
    let end_frame = ((region[region.len() - 1] + 1) * HOP_FRAMES).min(total_frames);
    (start_frame < end_frame).then_some(Note {
        start_frame,
        end_frame,
        hz: note.hz,
        midi: note.midi,
        cents: note.cents,
        confidence: note.confidence,
    })
}

/// Compare centres across a transition, leaving out the blurred middle.
/// For fast notes allow modest scatter over two 50 ms plateaus. Otherwise average
/// roughly one vibrato cycle per side. A continuous glide keeps gaining
/// contrast as the windows move apart; a step levels off.
fn step_strength(m: &[f32], i: usize) -> f32 {
    let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
    let range = |x: &[f32]| {
        let lo = x.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        hi - lo
    };
    let left = &m[i - 7..i - 2];
    let right = &m[i + 2..i + 7];
    let scatter = range(left).max(range(right));
    let movement = (mean(right) - mean(left)).abs();
    // A vibrato extremum can look flat too. A step concentrates more of
    // its movement near the centre than a rounded half-cycle does.
    let central = (mean(&m[i..i + 2]) - mean(&m[i - 2..i])).abs();
    if scatter < (movement / 5.).min(0.2) && central > 0.4 * movement {
        // Centre a flat-topped response on the actual change. Otherwise
        // equal neighbouring steps can suppress each other's entire peak.
        let inner = (mean(&m[i..i + 4]) - mean(&m[i - 4..i])).abs();
        return 0.75 * movement + 0.25 * inner;
    }
    if i < 28
        || i + 28 > m.len()
        || range(&m[i - 28..i - 3]) > 2.4
        || range(&m[i + 3..i + 28]) > 2.4
    {
        return 0.;
    }
    let contrast = |gap| (mean(&m[i + gap..i + gap + 18]) - mean(&m[i - gap - 18..i - gap])).abs();
    let near = contrast(2);
    if !(near * 0.65..=near * 1.35).contains(&contrast(10)) {
        return 0.;
    }
    near
}

fn segment_notes(pitches: &[Option<Pitch>], total_frames: usize) -> Vec<Note> {
    let mut notes = Vec::new();

    for region in voiced_regions(pitches) {
        if region.len() < MIN_NOTE_FRAMES {
            continue;
        }
        let midis: Vec<f32> = region
            .iter()
            .map(|&index| pitches[index].expect("voiced region index").midi)
            .collect();
        let mut segment_start = 0usize;
        let mut strengths = vec![0.; midis.len()];
        // Analysis path: the indexed range is kept as written so the bounds are unchanged.
        #[allow(clippy::needless_range_loop)]
        for i in 7..=midis.len().saturating_sub(7) {
            strengths[i] = step_strength(&midis, i);
        }
        // Select a single local maximum per transition (earlier on ties).
        for (split, &strength) in strengths.iter().enumerate() {
            if strength < SPLIT_SEMITONES
                || strengths[split.saturating_sub(8)..split]
                    .iter()
                    .any(|&s| s >= strength)
                || strengths[split + 1..(split + 9).min(midis.len())]
                    .iter()
                    .any(|&s| s > strength)
            {
                continue;
            }
            notes.extend(close_note(
                &region[segment_start..split],
                pitches,
                total_frames,
            ));
            segment_start = split;
        }

        notes.extend(close_note(&region[segment_start..], pitches, total_frames));
    }

    notes.sort_by_key(|note| note.start_frame);
    notes
}

fn build_observations(pitches: &[Option<Pitch>], total_frames: usize) -> Vec<Observation> {
    let mut observations = Vec::with_capacity(pitches.len());
    for (cell, pitch) in pitches.iter().enumerate() {
        let start_frame = cell * HOP_FRAMES;
        if start_frame >= total_frames {
            break;
        }
        let end_frame = (start_frame + HOP_FRAMES).min(total_frames);
        observations.push(match pitch {
            Some(pitch) => Observation {
                start_frame,
                end_frame,
                confidence: pitch.confidence,
                hz: Some(pitch.hz),
                midi: Some(pitch.midi),
                cents: Some(pitch.cents),
            },
            None => Observation {
                start_frame,
                end_frame,
                confidence: 0.0,
                hz: None,
                midi: None,
                cents: None,
            },
        });
    }
    observations
}

#[cfg(test)]
#[path = "../tests/common/pitch_cases.rs"]
mod pitch_cases;

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const SR: f64 = 48_000.0;

    fn silence(seconds: f64) -> Vec<[f32; 2]> {
        vec![[0.0; 2]; (seconds * SR).round() as usize]
    }

    fn append_tone(out: &mut Vec<[f32; 2]>, seconds: f64, hz: f64, amplitude: f64) {
        let count = (seconds * SR).round() as usize;
        for n in 0..count {
            let value = amplitude * (TAU * hz * n as f64 / SR).sin();
            out.push([value as f32; 2]);
        }
    }

    fn append_harmonics(out: &mut Vec<[f32; 2]>, seconds: f64, f0: f64, parts: &[(f64, f64, f64)]) {
        let count = (seconds * SR).round() as usize;
        for n in 0..count {
            let t = n as f64 / SR;
            let mut value = 0.0;
            for &(multiple, amplitude, phase) in parts {
                value += amplitude * (TAU * f0 * multiple * t + phase).sin();
            }
            out.push([value as f32; 2]);
        }
    }

    fn append_glide(
        out: &mut Vec<[f32; 2]>,
        seconds: f64,
        amplitude: f64,
        frequency: impl Fn(f64) -> f64,
    ) {
        let count = (seconds * SR).round() as usize;
        let mut phase = 0.0f64;
        for n in 0..count {
            let t = n as f64 / SR;
            let value = amplitude * phase.sin();
            out.push([value as f32; 2]);
            phase += TAU * frequency(t) / SR;
        }
    }

    fn cents_between(a_hz: f32, b_hz: f64) -> f64 {
        1200.0 * (a_hz as f64 / b_hz).log2()
    }

    fn voiced_observations(analysis: &Analysis) -> Vec<&Observation> {
        analysis
            .observations
            .iter()
            .filter(|observation| observation.hz.is_some())
            .collect()
    }

    #[test]
    fn steady_tone_gives_one_accurate_note_with_half_open_spans() {
        let mut audio = silence(0.1);
        append_tone(&mut audio, 0.5, 220.0, 0.25);
        audio.extend(silence(0.1));

        let analysis = analyze(&audio);
        assert_eq!(analysis.notes.len(), 1);
        assert!(!analysis.observations.is_empty());

        let mut expected_start = 0;
        for observation in &analysis.observations {
            assert_eq!(observation.start_frame, expected_start);
            assert!(observation.start_frame < observation.end_frame);
            assert!(observation.end_frame <= audio.len());
            expected_start = observation.end_frame;
            match (observation.hz, observation.midi, observation.cents) {
                (Some(hz), Some(midi), Some(cents)) => {
                    assert!(hz.is_finite() && midi.is_finite() && cents.is_finite());
                    assert!(observation.confidence > 0.0 && observation.confidence <= 1.0);
                    assert!(cents.abs() <= 50.0);
                }
                (None, None, None) => assert_eq!(observation.confidence, 0.0),
                other => panic!("partially populated pitch: {other:?}"),
            }
        }
        assert_eq!(expected_start, audio.len());

        let note = &analysis.notes[0];
        assert!(note.start_frame < note.end_frame);
        assert!(note.end_frame <= audio.len());
        assert!(note.start_frame <= 4_800 + 2 * HOP_FRAMES);
        assert!(note.end_frame + 2 * HOP_FRAMES >= 28_800);
        assert!(cents_between(note.hz, 220.0).abs() < 8.0, "{note:?}");
        assert!((note.midi - 57.0).abs() < 0.08, "{note:?}");
        assert!(note.confidence > 0.6, "{note:?}");

        let middle = &analysis.observations[30]; // 0.30 s, inside the tone
        assert!(cents_between(middle.hz.unwrap(), 220.0).abs() < 8.0);
        assert_eq!(middle.hz.map(f32::is_finite), Some(true));
        assert!(note.start_frame + 3 * HOP_FRAMES >= 4_800);
        assert!(note.end_frame <= 28_800 + HOP_FRAMES);
    }

    #[test]
    fn strong_second_harmonic_does_not_cause_octave_errors() {
        // The second harmonic is more than eight times the fundamental.
        let mut harmonic = silence(0.05);
        append_harmonics(
            &mut harmonic,
            0.5,
            196.0,
            &[(1.0, 0.12, 0.2), (2.0, 1.0, 0.4), (3.0, 0.05, 1.1)],
        );
        harmonic.extend(silence(0.05));

        let analysis = analyze(&harmonic);
        assert_eq!(analysis.notes.len(), 1, "{:?}", analysis.notes);
        assert!(
            cents_between(analysis.notes[0].hz, 196.0).abs() < 12.0,
            "{:?}",
            analysis.notes
        );
        for observation in voiced_observations(&analysis) {
            let hz = observation.hz.unwrap();
            assert!(cents_between(hz, 196.0).abs() < 20.0, "{observation:?}");
        }

        // A pure high tone must not be halved by subharmonic guessing.
        let mut pure = silence(0.05);
        append_tone(&mut pure, 0.5, 440.0, 0.3);
        pure.extend(silence(0.05));
        let pure_analysis = analyze(&pure);
        assert_eq!(pure_analysis.notes.len(), 1);
        assert!(
            cents_between(pure_analysis.notes[0].hz, 440.0).abs() < 8.0,
            "{:?}",
            pure_analysis.notes
        );
        assert!(
            pure_analysis
                .observations
                .iter()
                .filter_map(|observation| observation.hz)
                .all(|hz| cents_between(hz, 440.0).abs() < 15.0)
        );
    }

    #[test]
    fn weak_low_interference_does_not_pull_down_a_harmonic_voice() {
        for divisor in [2.0, 3.0, 4.0] {
            let mut audio = Vec::new();
            append_harmonics(
                &mut audio,
                0.4,
                440.0,
                &[
                    (1.0, 0.5, 0.0),
                    (2.0, 0.2, 0.4),
                    (3.0, 0.1, 0.7),
                    (1.0 / divisor, 0.05, 0.2),
                ],
            );
            let a = analyze(&audio);
            assert_eq!(a.notes.len(), 1, "{:?}", a.notes);
            assert!(
                cents_between(a.notes[0].hz, 440.0).abs() < 10.0,
                "{:?}",
                a.notes
            );
            for cell in &a.observations[4..36] {
                assert!(
                    cents_between(cell.hz.unwrap(), 440.0).abs() < 10.0,
                    "{cell:?}"
                );
            }
        }
    }

    #[test]
    fn vibrato_and_continuous_slide_do_not_invent_notes() {
        let mut vibrato = silence(0.05);
        append_glide(&mut vibrato, 0.8, 0.25, |t| {
            let cents = 50.0 * (TAU * 5.5 * t).sin();
            330.0 * 2.0f64.powf(cents / 1200.0)
        });
        vibrato.extend(silence(0.05));

        let vibrato_analysis = analyze(&vibrato);
        assert_eq!(
            vibrato_analysis.notes.len(),
            1,
            "{:?}",
            vibrato_analysis.notes
        );
        let vibrato_note = &vibrato_analysis.notes[0];
        assert!(
            cents_between(vibrato_note.hz, 330.0).abs() < 12.0,
            "{vibrato_note:?}"
        );
        let vibrato_hz: Vec<f32> = voiced_observations(&vibrato_analysis)
            .iter()
            .map(|observation| observation.hz.unwrap())
            .collect();
        let lowest = vibrato_hz.iter().copied().fold(f32::INFINITY, f32::min);
        let highest = vibrato_hz.iter().copied().fold(0.0f32, f32::max);
        let observed_cents = 1200.0 * (highest as f64 / lowest as f64).log2();
        assert!(
            observed_cents > 55.0,
            "vibrato was not tracked: {observed_cents}"
        );
        assert!(
            observed_cents < 130.0,
            "vibrato range too wide: {observed_cents}"
        );

        // An uninterrupted exponential glide through more than a fifth.
        let mut slide = silence(0.05);
        append_glide(&mut slide, 0.8, 0.25, |t| {
            180.0 * (300.0f64 / 180.0).powf(t / 0.8)
        });
        slide.extend(silence(0.05));

        let slide_analysis = analyze(&slide);
        assert_eq!(slide_analysis.notes.len(), 1, "{:?}", slide_analysis.notes);
        let slide_note = &slide_analysis.notes[0];
        assert!(
            slide_note.midi > 57.0 && slide_note.midi < 63.0,
            "{slide_note:?}"
        );
        let hz: Vec<f32> = voiced_observations(&slide_analysis)
            .iter()
            .map(|observation| observation.hz.unwrap())
            .collect();
        assert!(cents_between(hz[0], 180.0).abs() < 45.0, "{}", hz[0]);
        assert!(
            cents_between(hz[hz.len() - 1], 300.0).abs() < 45.0,
            "{}",
            hz[hz.len() - 1]
        );

        // A slow glide is locally flat enough to look like a plateau, but it
        // never arrives from a distant pitch and must still stay one note.
        let mut slow = silence(0.05);
        append_glide(&mut slow, 0.8, 0.25, |t| {
            200.0 * (260.0f64 / 200.0).powf(t / 0.8)
        });
        slow.extend(silence(0.05));
        let slow_analysis = analyze(&slow);
        assert_eq!(slow_analysis.notes.len(), 1, "{:?}", slow_analysis.notes);
    }

    #[test]
    fn equal_steps_have_distinct_centred_peaks() {
        let track: Vec<_> = (0..100)
            .map(|i| Some(pitch_from_midi(57. + (i / 10) as f32, 1.)))
            .collect();
        let notes = segment_notes(&track, track.len() * HOP_FRAMES);
        assert_eq!(notes.len(), 10);
        for (i, note) in notes.iter().enumerate() {
            assert_eq!(note.start_frame, i * 10 * HOP_FRAMES);
        }
    }

    #[test]
    fn despike_is_time_symmetric_at_a_dropout() {
        let mut track = vec![Some(pitch_from_midi(57., 1.)); 16];
        track[3] = None;
        let mut reversed = track.clone();
        reversed.reverse();
        despike_octave_jumps(&mut track);
        despike_octave_jumps(&mut reversed);
        reversed.reverse();
        assert_eq!(
            track.iter().map(Option::is_some).collect::<Vec<_>>(),
            reversed.iter().map(Option::is_some).collect::<Vec<_>>()
        );
        assert!(track[0].is_none() && track[1].is_some() && track[2].is_some());
    }

    #[test]
    fn weak_fundamental_without_odd_overtones_is_not_a_confident_octave() {
        for ratio in [0.06, 0.08, 0.10, 0.12] {
            let mut audio = Vec::new();
            append_harmonics(&mut audio, 0.4, 196., &[(1., ratio, 0.2), (2., 1., 0.4)]);
            let a = analyze(&audio);
            for cell in voiced_observations(&a) {
                assert!(
                    cents_between(cell.hz.unwrap(), 196.).abs() < 20.,
                    "{ratio}: {cell:?}"
                );
            }
            if ratio >= 0.12 {
                assert_eq!(a.notes.len(), 1);
            }
        }
    }

    #[test]
    fn short_steps_with_jitter_and_noise() {
        pitch_cases::perturbed(|keys, audio| {
            let notes = analyze(&audio).notes;
            let actual: Vec<_> = notes.iter().map(|n| n.midi.round() as i32).collect();
            assert_eq!(actual, keys, "{notes:?}");
        });
    }

    #[test]
    fn legato_centres_survive_modulation_and_short_landings() {
        for (depth, rate) in [(0., 0.), (0.3, 5.), (0.5, 5.5), (1., 6.5)] {
            for step in [-2., -1., 0.9, 1., 2., 7.] {
                let mut audio = Vec::new();
                append_glide(&mut audio, 1., 0.3, |t| {
                    let centre = if t < 0.5 { 0. } else { step };
                    220. * ((centre + depth * (TAU * rate * t).sin()) / 12.).exp2()
                });
                let notes = analyze(&audio).notes;
                assert_eq!(notes.len(), 2, "{depth} {step}: {notes:?}");
                assert!(
                    (notes[0].midi - 57.).abs() < 0.4
                        && (notes[1].midi - 57. - step as f32).abs() < 0.4,
                    "{notes:?}"
                );
                assert!(notes[1].start_frame.abs_diff(24000) <= 4800, "{notes:?}");
            }
        }
        let mut slide = Vec::new();
        append_glide(&mut slide, 1., 0.3, |t| {
            220. * (((t - 0.46) / 0.08).clamp(0., 1.) / 6.).exp2()
        });
        assert_eq!(analyze(&slide).notes.len(), 2);
        let mut run = Vec::new();
        append_glide(&mut run, 0.6, 0.3, |t| {
            220. * ((10. * t).floor() / 12.).exp2()
        });
        let notes = analyze(&run).notes;
        assert_eq!(
            notes
                .iter()
                .map(|n| n.midi.round() as i32)
                .collect::<Vec<_>>(),
            [57, 58, 59, 60, 61, 62],
            "{notes:?}"
        );
    }

    #[test]
    fn resonant_breath_has_no_voiced_cells() {
        for mut seed in [17u32, 73, 939, 98765] {
            // White excitation through a damped pole pair at 850 Hz, bandwidth 250 Hz.
            let r = (-PI * 250. / SR).exp();
            let a = 2. * r * (TAU * 850. / SR).cos();
            let (mut y, mut prev) = (0., 0.);
            let mut audio = silence(0.5);
            for frame in &mut audio {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let x = f64::from(seed) / f64::from(u32::MAX) - 0.5;
                (y, prev) = (0.01 * x + a * y - r * r * prev, y);
                *frame = [y as f32; 2];
            }
            let result = analyze(&audio);
            assert!(
                result
                    .observations
                    .iter()
                    .all(|o| o.hz.is_none() && o.confidence == 0.)
            );
        }
    }

    #[test]
    fn legato_note_change_is_split() {
        let mut audio = silence(0.05);
        append_tone(&mut audio, 0.3, 196.0, 0.25);
        append_tone(&mut audio, 0.3, 294.0, 0.25);
        audio.extend(silence(0.05));

        let analysis = analyze(&audio);
        assert_eq!(analysis.notes.len(), 2, "{:?}", analysis.notes);
        assert!(cents_between(analysis.notes[0].hz, 196.0).abs() < 12.0);
        assert!(cents_between(analysis.notes[1].hz, 294.0).abs() < 12.0);
        assert!(analysis.notes[0].end_frame <= analysis.notes[1].start_frame);
    }

    #[test]
    fn rejects_silence_noise_breath_and_sibilance() {
        let silent = analyze(&silence(0.25));
        assert_eq!(silent.observations.len(), 25);
        assert!(silent.notes.is_empty());
        assert!(
            silent
                .observations
                .iter()
                .all(|o| o.hz.is_none() && o.confidence == 0.0)
        );

        let mut state = 0x1234_5678u32;
        let mut next_noise = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f64 / u32::MAX as f64) * 2.0 - 1.0
        };

        // White noise.
        let mut white = Vec::new();
        for _ in 0..(0.35 * SR) as usize {
            let value = (0.3 * next_noise()) as f32;
            white.push([value; 2]);
        }
        let white_analysis = analyze(&white);
        assert!(
            white_analysis.notes.is_empty(),
            "{:?}",
            white_analysis.notes
        );

        // Low-passed, slowly swelling breath-like noise.
        let mut breath = Vec::new();
        let mut low = 0.0;
        let count = (0.4 * SR) as usize;
        for n in 0..count {
            low = 0.72 * low + 0.28 * next_noise();
            let envelope = 0.25 + 0.75 * (PI * n as f64 / count as f64).sin();
            let value = (0.35 * envelope * low) as f32;
            breath.push([value; 2]);
        }
        let breath_analysis = analyze(&breath);
        assert!(
            breath_analysis.notes.is_empty(),
            "{:?}",
            breath_analysis.notes
        );

        // High-frequency sibilance: high-pass noise, amplitude modulated.
        let mut high_pass_state = 0.0;
        let mut sibilance = Vec::new();
        let count = (0.4 * SR) as usize;
        for n in 0..count {
            let raw = next_noise();
            high_pass_state = 0.55 * high_pass_state + 0.45 * raw;
            let high = raw - high_pass_state; // removes most low-frequency energy
            let envelope = 0.4 + 0.6 * (TAU * 9.0 * n as f64 / SR).sin().abs();
            let value = (0.5 * envelope * high) as f32;
            sibilance.push([value; 2]);
        }
        let sibilance_analysis = analyze(&sibilance);
        assert!(
            sibilance_analysis.notes.is_empty(),
            "{:?}",
            sibilance_analysis.notes
        );
    }

    #[test]
    fn high_band_tones_do_not_alias_into_notes() {
        for hz in [11_200.0, 11_780.0, 12_440.0] {
            let mut audio = Vec::new();
            append_tone(&mut audio, 0.25, hz, 0.8);
            let result = analyze(&audio);
            assert!(result.notes.is_empty(), "{hz}: {:?}", result.notes);
            assert!(result.observations.iter().all(|o| o.hz.is_none()));
        }
    }

    #[test]
    fn nonfinite_frames_are_rejected_without_poisoning_results() {
        let mut audio = silence(0.4);
        let count = audio.len();
        let mut phase = 0.0f64;
        for frame in &mut audio {
            let value = (0.25 * phase.sin()) as f32;
            *frame = [value; 2];
            phase += TAU * 220.0 / SR;
        }
        let bad_a = 10_000;
        let bad_b = 10_000 + HOP_FRAMES * 4;
        audio[bad_a] = [f32::NAN, 0.0];
        audio[bad_b] = [0.0, f32::NEG_INFINITY];

        let analysis = analyze(&audio);
        assert!(!analysis.observations.is_empty());
        for (cell, observation) in analysis.observations.iter().enumerate() {
            let overlaps_bad = (bad_a / HOP_FRAMES == cell) || (bad_b / HOP_FRAMES == cell);
            if overlaps_bad {
                assert_eq!(observation.hz, None, "{observation:?}");
                assert_eq!(observation.confidence, 0.0);
            }
            if let Some(hz) = observation.hz {
                assert!(hz.is_finite());
                assert!(cents_between(hz, 220.0).abs() < 20.0);
            }
        }
        for note in &analysis.notes {
            assert!(note.start_frame < note.end_frame);
            assert!(note.end_frame <= count);
            assert!(note.hz.is_finite() && note.midi.is_finite() && note.cents.is_finite());
            assert!(!(note.start_frame <= bad_a && bad_a < note.end_frame));
            assert!(!(note.start_frame <= bad_b && bad_b < note.end_frame));
        }

        let all_bad = vec![[f32::NAN, f32::INFINITY]; 4_800];
        let bad_analysis = analyze(&all_bad);
        assert!(bad_analysis.notes.is_empty());
        assert!(bad_analysis.observations.iter().all(|o| o.hz.is_none()));
    }

    #[test]
    fn wide_vibrato_stays_connected() {
        for &(depth, phase, rate) in &[
            (75.0f64, 0.0f64, 5.5),
            (55.0, 0.0, 6.0),
            (60.0, 0.7, 6.25),
            (100.0, 0.0, 4.0),
            (100.0, 1.57, 5.5),
            (120.0, 0.0, 6.0),
        ] {
            let mut audio = silence(0.05);
            append_glide(&mut audio, 0.8, 0.25, |t| {
                let cents = depth * (TAU * rate * t + phase).sin();
                330.0 * 2.0f64.powf(cents / 1200.0)
            });
            audio.extend(silence(0.05));
            let a = analyze(&audio);
            assert_eq!(a.notes.len(), 1, "{depth}: {:?}", a.notes);
        }
    }

    #[test]
    fn interpolates_at_range_edges() {
        for &f in &[65.0f64, 70.0, 82.41, 1000.0, 1046.5, 1090.0, 1100.0] {
            let mut audio = silence(0.05);
            append_tone(&mut audio, 0.4, f, 0.2);
            audio.extend(silence(0.05));
            let a = analyze(&audio);
            assert_eq!(a.notes.len(), 1, "{f}: {:?}", a.notes);
            assert!(
                cents_between(a.notes[0].hz, f).abs() < 8.0,
                "{f}: {:?}",
                a.notes
            );
        }
    }

    #[test]
    fn empty_and_tiny_inputs_are_safe() {
        let empty = analyze(&[]);
        assert!(empty.observations.is_empty() && empty.notes.is_empty());

        let short = analyze(&[[0.2, 0.2]; 100]);
        assert_eq!(short.observations.len(), 1);
        assert_eq!(short.observations[0].end_frame, 100);
        assert!(short.notes.is_empty());
    }
}
