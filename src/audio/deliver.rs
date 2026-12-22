//! `deliver FILE OUT.wav JSON` writes one finished file: exactly the requested
//! number of frames of the print, a controlled ending instead of the fixed 4 s
//! tail, and one constant gain to a target loudness. `fit FILE JSON` builds the
//! same words in memory and reports whether the score meets the request.
//!
//! The words start as `print_range` over every layer, so they are the bytes of
//! `render`'s `mix.wav` until the ending or a gain changes them. Nothing here
//! clips or wraps: limiting is explicit and precedes requantization.
//! Every level in a response is measured on the words it describes.
use super::processing::{self, Reduction};
use super::{RATE, Stems, grid, print_range, processing::true_peak, write_wav};
use crate::{
    loudness::{self, FULL_SCALE, Reading},
    model::Project,
    store,
    timing::{self, Request, Use, frame_seconds, seconds_to_frame},
};
use serde_json::{Value, json};
use std::{io::Write, path::Path};

/// How the end of the delivery was made.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ending {
    /// The whole print, ending with its own 250 ms fade at the end of the tail.
    Print,
    /// Cut before the print ends, with a linear fade over `fade` frames.
    Fade(usize),
    /// Cut before the print ends with no fade.
    Cut,
    /// The whole print, then this many frames of digital silence.
    Padded(usize),
}

impl Ending {
    fn of(frames: usize, print: usize, fade: usize) -> Self {
        match frames.cmp(&print) {
            std::cmp::Ordering::Equal => Ending::Print,
            std::cmp::Ordering::Greater => Ending::Padded(frames - print),
            std::cmp::Ordering::Less if fade == 0 => Ending::Cut,
            std::cmp::Ordering::Less => Ending::Fade(fade.min(frames)),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Ending::Print => "print",
            Ending::Fade(_) => "fade",
            Ending::Cut => "cut",
            Ending::Padded(_) => "padded",
        }
    }
}

/// The first `frames` frames of the print (`print` holds at most that many),
/// padded with zeros, and with the ending's fade applied: frame `n` of the
/// last `f` is multiplied by `(frames − 1 − n) / f`, so the last frame is
/// exactly zero. Products are rounded half away from zero.
fn shape(mut words: Vec<[i32; 2]>, frames: usize, ending: Ending) -> Vec<[i32; 2]> {
    words.resize(frames, [0; 2]);
    if let Ending::Fade(f) = ending {
        // Frame `frames - f + i` gets `(f - 1 - i) / f`.
        for (i, frame) in words[frames - f..].iter_mut().enumerate() {
            let g = (f - 1 - i) as f64 / f as f64;
            for x in frame {
                *x = scale(*x, g) as i32;
            }
        }
    }
    words
}

/// Largest absolute word.
fn peak(words: &[[i32; 2]]) -> u32 {
    words
        .iter()
        .flatten()
        .map(|x| x.unsigned_abs())
        .max()
        .unwrap_or(0)
}

/// The words a ceiling allows, separately for each sign: the signed 24-bit
/// range is asymmetric, so at 0 dBFS a word may be −8,388,608 but at most
/// +8,388,607.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limits {
    positive: f64,
    negative: f64,
}

impl Limits {
    /// `None` is the whole signed 24-bit range.
    fn of(ceiling_dbfs: Option<f64>) -> Self {
        let magnitude = ceiling_dbfs.map_or(FULL_SCALE, |c| {
            (FULL_SCALE * 10f64.powf(c / 20.)).floor().min(FULL_SCALE)
        });
        Limits {
            positive: magnitude.min(FULL_SCALE - 1.),
            negative: magnitude,
        }
    }

    fn allow(&self, (low, high): (f64, f64)) -> bool {
        high <= self.positive && -low <= self.negative
    }
}

/// The smallest and largest word (each at least as far from zero as zero).
fn extremes(words: &[[i32; 2]]) -> (f64, f64) {
    words.iter().flatten().fold((0., 0.), |(low, high), &x| {
        (f64::min(low, x.into()), f64::max(high, x.into()))
    })
}

/// One sample times a gain, rounded half away from zero: the one rounding
/// rule for the fade and the gain.
pub(super) fn scale(x: i32, gain: f64) -> f64 {
    (f64::from(x) * gain).round()
}

/// One constant gain, requantized to 24-bit by rounding half away from zero.
/// No dither. `None` if any word would leave `limits` (so it never wraps).
fn gained(words: &[[i32; 2]], gain: f64, limits: Limits) -> Option<Vec<[i32; 2]>> {
    let (low, high) = extremes(words);
    // Rounding is monotonic, so the extremes map to the extremes.
    if !limits.allow((scale(low as i32, gain), scale(high as i32, gain))) {
        return None;
    }
    Some(
        words
            .iter()
            .map(|w| w.map(|x| scale(x, gain) as i32))
            .collect(),
    )
}

/// The largest gain whose words stay within `limits`, found on the words.
fn largest_gain(words: &[[i32; 2]], limits: Limits) -> f64 {
    let (low, high) = extremes(words);
    let mut gain = f64::INFINITY;
    if high > 0. {
        gain = gain.min((limits.positive + 0.5) / high);
    }
    if low < 0. {
        gain = gain.min((limits.negative + 0.5) / -low);
    }
    // At exactly half a step the word rounds away from zero: step down to the
    // first gain that really fits. A few steps at most.
    while !limits.allow((scale(low as i32, gain), scale(high as i32, gain))) {
        gain = gain.next_down();
    }
    gain
}

fn db(gain: f64) -> f64 {
    20. * gain.log10()
}

fn gain_of(db: f64) -> f64 {
    10f64.powf(db / 20.)
}

/// Built words, or the reason the request cannot be met without clipping.
struct Built {
    reduction: Reduction,
    true_peak_dbtp: Option<f64>,
    before_dbtp: Option<f64>,
    words: Vec<[i32; 2]>,
    ending: Ending,
    /// After the ending, before any gain.
    before: Reading,
    /// The written words (or, on a refusal, the words before gain).
    after: Reading,
    gain: f64,
    /// False when `loudest` took the place of the target.
    target_met: bool,
    /// Measured: the loudness of these words at the largest gain the ceiling
    /// allows (the default ceiling if none applies). Only needed on fit or refusal.
    max_target_lufs: Option<f64>,
    max_target_ceiling: f64,
    common_trim_db: f32,
    tail_risk: bool,
    /// The layers with the highest sample peaks over the delivered frames of
    /// the print (after the common trim, before any delivery gain).
    loudest: Vec<(String, f64)>,
    print_frames: usize,
    score_frames: usize,
    /// `None` when the request can be met.
    refusal: Option<Refusal>,
}

#[derive(Debug, PartialEq)]
enum Refusal {
    /// No target: the print itself is above an explicit ceiling.
    PrintAboveCeiling {
        peak_dbfs: f64,
        max_lufs: Option<f64>,
    },
    /// The ceiling stops the gain short of the target. `reached` is measured
    /// at the largest gain that fits; the peak at the target is an estimate.
    TooLoud {
        reached: f64,
        estimated_peak_dbfs: f64,
    },
    /// The gain search could not get within 0.5 LU of the target (blocks
    /// crossing the −70 LUFS gate make loudness jump with gain).
    Unreachable { reached: Option<f64>, gain_db: f64 },
    /// A target was asked for, but nothing in the file passes the −70 LUFS gate.
    NoLoudness,
}

/// Within this of the target the search stops.
const AIM_LU: f64 = 0.05;
/// A delivery further than this from its target is never written.
const LIMIT_LU: f64 = 0.5;
/// Loudness measurements the gain search may make.
const STEPS: usize = 12;

/// The words after the ending and the gain, and their levels.
struct Finished {
    before_peak: f64,
    after_peak: f64,
    words: Vec<[i32; 2]>,
    before: Reading,
    after: Reading,
    gain: f64,
    max_target_lufs: Option<f64>,
    refusal: Option<Refusal>,
}

#[cfg(test)]
thread_local! {
    static LOUDNESS_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn measure_words(words: &[[i32; 2]]) -> Reading {
    #[cfg(test)]
    LOUDNESS_SCANS.with(|scans| scans.set(scans.get() + 1));
    loudness::measure_words(words)
}

/// Measured loudness of `words` at a gain (`None` if it would leave `limits`).
fn measure_at(words: &[[i32; 2]], gain: f64, limits: Limits) -> Option<(Vec<[i32; 2]>, Reading)> {
    let out = gained(words, gain, limits)?;
    let reading = measure_words(&out);
    Some((out, reading))
}

#[cfg(test)]
fn finish(
    words: Vec<[i32; 2]>,
    frames: usize,
    ending: Ending,
    target: Option<f64>,
    ceiling_dbfs: Option<f64>,
    report_ceiling: f64,
    report_max: bool,
) -> Finished {
    finish_with(
        words,
        frames,
        ending,
        Level {
            target,
            ceiling_dbfs,
            report_ceiling,
            report_max,
            fixed: None,
            dbtp: report_ceiling.max(-1.),
        },
    )
}

#[derive(Clone, Copy)]
struct Level {
    target: Option<f64>,
    ceiling_dbfs: Option<f64>,
    report_ceiling: f64,
    report_max: bool,
    fixed: Option<f64>,
    dbtp: f64,
}

/// The largest gain that keeps a true peak under `dbtp`. Each FIR has absolute
/// tap sum < 4: reserve two PCM words for rounding after the predicted gain,
/// then meter the actual result.
fn true_peak_gain(before_peak: f64, dbtp: f64) -> f64 {
    (gain_of(dbtp) - 2. / FULL_SCALE) / before_peak
}

/// Apply the ending, then a gain that brings the measured loudness of the
/// final words to `target`, never past `ceiling_dbfs`. Every figure returned
/// is measured on the words it describes. Measure the loudest possible target
/// at `report_ceiling` only on refusal or when `report_max` is set (for fit).
fn finish_with(words: Vec<[i32; 2]>, frames: usize, ending: Ending, level: Level) -> Finished {
    let Level {
        target,
        ceiling_dbfs,
        report_ceiling,
        report_max,
        fixed,
        dbtp,
    } = level;
    let shaped = shape(words, frames, ending);
    let before = measure_words(&shaped);
    let before_peak = true_peak(&shaped);
    let ceiling = gain_of(dbtp);
    let tp_gain = true_peak_gain(before_peak, dbtp);
    let limits = Limits::of(ceiling_dbfs);
    let measure_max = |words: &[[i32; 2]], needed: bool| {
        if !needed || before.integrated_lufs.is_none() {
            return None;
        }
        let top = Limits::of(Some(report_ceiling));
        let max_gain = largest_gain(words, top).min(tp_gain);
        measure_at(words, max_gain, top).and_then(|(_, r)| r.integrated_lufs)
    };
    let unchanged = |words, max_target_lufs, refusal| Finished {
        before_peak,
        after_peak: before_peak,
        words,
        before,
        after: before,
        gain: 1.,
        max_target_lufs,
        refusal,
    };
    let Some(target) = target else {
        let gain = fixed.unwrap_or(1.);
        if gain == 1. && limits.allow(extremes(&shaped)) && before_peak <= ceiling {
            let max = measure_max(&shaped, report_max);
            return unchanged(shaped, max, None);
        }
        if gain != 1.
            && let Some((words, after)) = measure_at(&shaped, gain, limits)
            && let after_peak = true_peak(&words)
            && after_peak <= ceiling
        {
            return Finished {
                words,
                before,
                after,
                before_peak,
                after_peak,
                gain,
                max_target_lufs: measure_max(&shaped, report_max),
                refusal: None,
            };
        }
        let max = measure_max(&shaped, true);
        let refusal = Refusal::PrintAboveCeiling {
            peak_dbfs: db(f64::from(peak(&shaped)) / FULL_SCALE) + db(gain),
            max_lufs: max,
        };
        return unchanged(shaped, max, Some(refusal));
    };
    let Some(measured) = before.integrated_lufs else {
        return unchanged(shaped, None, Some(Refusal::NoLoudness));
    };
    let ceiling_gain = largest_gain(&shaped, limits).min(tp_gain);
    // Measure, step by the remaining difference, and bracket: loudness is not
    // exactly proportional to gain where blocks cross the −70 LUFS gate.
    let mut gain = gain_of(target - measured).min(ceiling_gain);
    let (mut quiet, mut loud): (Option<f64>, Option<f64>) = (None, None);
    let mut best: Option<(f64, Vec<[i32; 2]>, Reading, f64)> = None;
    let mut at_ceiling = None;
    for _ in 0..STEPS {
        let (out, reading) = measure_at(&shaped, gain, limits).expect("gain within the ceiling");
        let off = reading
            .integrated_lufs
            .map_or(f64::INFINITY, |l| target - l);
        if gain == ceiling_gain {
            at_ceiling = Some(reading);
        }
        if best.as_ref().is_none_or(|b| off.abs() < b.3.abs()) {
            best = Some((gain, out, reading, off));
        }
        if off.abs() <= AIM_LU {
            break;
        }
        if off > 0. {
            quiet = Some(quiet.map_or(gain, |q: f64| q.max(gain)));
            if gain >= ceiling_gain {
                break; // the ceiling stops it here
            }
        } else {
            loud = Some(loud.map_or(gain, |l: f64| l.min(gain)));
        }
        let step = if off.is_finite() {
            gain_of(off)
        } else {
            gain_of(10.)
        };
        let mut next = (gain * step).min(ceiling_gain);
        if let (Some(q), Some(l)) = (quiet, loud)
            && !(q < next && next < l)
        {
            next = (q * l).sqrt();
        }
        if next == gain {
            break;
        }
        gain = next;
    }
    let (gain, words, after, off) = best.expect("at least one measurement");
    if off.abs() > AIM_LU
        && let Some(reached) = at_ceiling.and_then(|r| r.integrated_lufs)
        && reached < target
    {
        // Short of the target only because of the ceiling: refuse, with the
        // measured loudest target. The peak at the target is extrapolated.
        let needed = ceiling_gain * gain_of(target - reached);
        let (low, high) = extremes(&shaped);
        let estimated = high.max(-low) * needed / FULL_SCALE;
        let refusal = Refusal::TooLoud {
            reached,
            estimated_peak_dbfs: db(estimated),
        };
        return Finished {
            gain: ceiling_gain,
            ..unchanged(shaped, Some(reached), Some(refusal))
        };
    }
    // Even if gating defeats the bracket, a retry at the measured
    // ceiling (or its rounded-down hundredth) has a known solution.
    if off.abs() > AIM_LU
        && at_ceiling.is_none()
        && let Some((out, r)) = measure_at(&shaped, ceiling_gain, limits)
        && r.integrated_lufs
            .is_some_and(|l| (l - target).abs() <= AIM_LU)
    {
        return Finished {
            after_peak: true_peak(&out),
            before_peak,
            words: out,
            before,
            after: r,
            gain: ceiling_gain,
            max_target_lufs: r.integrated_lufs,
            refusal: None,
        };
    }
    if off.abs() <= LIMIT_LU {
        return Finished {
            before_peak,
            after_peak: true_peak(&words),
            words,
            before,
            after,
            gain,
            max_target_lufs: measure_max(&shaped, report_max),
            refusal: None,
        };
    }
    let refusal = Refusal::Unreachable {
        reached: after.integrated_lufs,
        gain_db: db(gain),
    };
    let max = measure_max(&shaped, true);
    Finished {
        gain,
        ..unchanged(shaped, max, Some(refusal))
    }
}

/// Only try limiting when the bit-exact constant-gain path has refused.
/// A refusal leaves the original shaped words in `f`; every search step
/// starts from those, never from a clipped or previously limited candidate.
fn try_limit(f: &mut Finished, req: &Request) -> Reduction {
    if req.limiter != Some(true) || matches!(f.refusal, None | Some(Refusal::NoLoudness)) {
        return Reduction::NONE;
    }
    let mut gain = match req.target_lufs {
        // Near the gate a low extrapolated input can itself gate out after
        // limiting. Start at unity there, then bracket using measured levels.
        Some(target) if target < -60. => 1.,
        Some(target) => gain_of(target - f.before.integrated_lufs.unwrap()),
        None => req.gain.unwrap_or(1.),
    };
    let limits = Limits::of(req.ceiling());
    // Include the integer sample limit in the detector threshold. A float
    // just below the stated ceiling can otherwise round to a forbidden word.
    let ceiling = gain_of(req.true_ceiling()).min(limits.positive / FULL_SCALE);
    // For a peak-limited target, the strict ceiling gives us the quiet
    // endpoint even if it gated out. A limiter's response can be almost
    // flat: bracket and bisect in dB, don't keep adding the LU shortfall.
    let mut quiet = req
        .target_lufs
        .filter(|&t| f.max_target_lufs.is_none_or(|max| max < t))
        .map(|_| {
            largest_gain(&f.words, limits)
                .min((gain_of(req.true_ceiling()) - 2. / FULL_SCALE) / f.before_peak)
        })
        .filter(|&q| q < gain);
    let mut loud = None;
    for _ in 0..STEPS {
        // Leave ample floating-point headroom for reconstruction. No
        // useful target requires more than this, even from a single LSB.
        if gain > 1e12 {
            break;
        }
        let mut audio: Vec<_> = f
            .words
            .iter()
            .map(|w| w.map(|v| (v as f64 * gain / FULL_SCALE) as f32))
            .collect();
        let mut reduction = processing::limit(&mut audio, ceiling);
        // A peak between limiter phases can need a final linked trim.
        // Check the float range before converting to PCM, then check the
        // reconstructed peak on exactly the words that would be written.
        let mut trim = 1.;
        let mut candidate = None;
        for _ in 0..2 {
            let mut words = Vec::with_capacity(audio.len());
            for pair in &audio {
                let v = pair.map(|x| (f64::from(x) * trim * FULL_SCALE).round());
                if !limits.allow((v[0].min(v[1]), v[0].max(v[1]))) {
                    return Reduction::NONE;
                }
                words.push(v.map(|x| x as i32));
            }
            let peak = true_peak(&words);
            if peak <= gain_of(req.true_ceiling()) {
                candidate = Some((words, peak));
                break;
            }
            trim = (gain_of(req.true_ceiling()) - 4. / FULL_SCALE) / peak;
            reduction.trim(trim);
        }
        let Some((words, peak)) = candidate else {
            break;
        };
        let reading = measure_words(&words);
        if let Some(target) = req.target_lufs {
            let off = reading
                .integrated_lufs
                .map_or(f64::INFINITY, |lufs| target - lufs);
            if off.abs() > AIM_LU {
                if off > 0. {
                    quiet = Some(gain);
                } else {
                    loud = Some(gain);
                }
                let next = match (quiet, loud) {
                    (Some(q), Some(l)) => (q * l).sqrt(),
                    (Some(_), None) => gain * gain_of(off.clamp(3., 18.)),
                    (None, Some(_)) => gain * gain_of(off.clamp(-18., -3.)),
                    (None, None) => unreachable!(),
                };
                if next == gain {
                    break;
                }
                gain = next;
                continue;
            }
        }
        f.words = words;
        f.after = reading;
        f.after_peak = peak;
        f.gain = gain;
        f.refusal = None;
        return reduction;
    }
    Reduction::NONE
}

/// `loudest`: without a target, or with one that does not fit, the largest
/// constant gain both ceilings allow, the one `max_target_lufs` is measured
/// at. True when the words are now that gain's.
fn fall_back_to_loudest(f: &mut Finished, req: &Request) -> bool {
    if !req.loudest() || (req.target_lufs.is_some() && f.refusal.is_none()) {
        return false;
    }
    if f.before.integrated_lufs.is_none() {
        f.refusal = Some(Refusal::NoLoudness);
        return false;
    }
    // No gain has been applied: these are still the words after the ending.
    let limits = Limits::of(req.ceiling());
    let gain =
        largest_gain(&f.words, limits).min(true_peak_gain(f.before_peak, req.true_ceiling()));
    let (words, after) = measure_at(&f.words, gain, limits).expect("gain within the ceiling");
    let Some(reached) = after.integrated_lufs else {
        f.refusal = Some(Refusal::NoLoudness);
        return false;
    };
    // Where the gate makes loudness jump, a target below the loudest can be
    // unreachable. Never answer it with something louder.
    if req.target_lufs.is_some_and(|target| reached >= target) {
        return false;
    }
    f.after_peak = true_peak(&words);
    f.words = words;
    f.after = after;
    f.gain = gain;
    f.max_target_lufs = Some(reached);
    f.refusal = None;
    true
}

fn build(
    project: &Project,
    cache: &mut Stems,
    req: &Request,
    report_max: bool,
) -> Result<Built, String> {
    let (_, print_frames) = grid(project);
    let frames = req.frames();
    let ending = Ending::of(frames, print_frames, seconds_to_frame(req.fade()));
    let all = vec![true; project.layers.len()];
    let excerpt = print_range(project, cache, &all, 0..frames.min(print_frames), true)?;
    let loudest = excerpt.loudest(3);
    let report_ceiling = req.ceiling().unwrap_or(timing::DEFAULT_CEILING);
    let mut f = finish_with(
        excerpt.words,
        frames,
        ending,
        Level {
            target: req.target_lufs,
            ceiling_dbfs: req.ceiling(),
            report_ceiling,
            report_max,
            fixed: req.gain,
            dbtp: req.true_ceiling(),
        },
    );
    let reduction = try_limit(&mut f, req);
    let target_met = !fall_back_to_loudest(&mut f, req);
    if f.refusal.is_none() && f.after_peak > gain_of(req.true_ceiling()) {
        return Err("final true peak exceeds ceiling_dbtp; nothing written".into());
    }
    Ok(Built {
        reduction,
        true_peak_dbtp: (f.after_peak > 0.).then(|| db(f.after_peak)),
        before_dbtp: (f.before_peak > 0.).then(|| db(f.before_peak)),
        words: f.words,
        ending,
        before: f.before,
        after: f.after,
        gain: f.gain,
        target_met,
        max_target_lufs: f.max_target_lufs,
        max_target_ceiling: report_ceiling,
        common_trim_db: excerpt.common_trim_db,
        tail_risk: excerpt.tail_risk,
        loudest,
        print_frames,
        score_frames: project.clock().frame(project.beats),
        refusal: f.refusal,
    })
}

/// Two levels with enough decimals (2 to 6) that they read differently.
fn apart(a: f64, b: f64) -> (String, String) {
    for d in 2..6 {
        let (x, y) = (format!("{a:.d$}"), format!("{b:.d$}"));
        if x != y {
            return (x, y);
        }
    }
    (format!("{a:.6}"), format!("{b:.6}"))
}

/// A target an agent can ask for: the measured maximum, rounded down.
fn floor_hundredth(lufs: f64) -> f64 {
    (lufs * 100.).floor() / 100.
}

// Keep markers, fade and both ceilings; never transfer overwrite permission.
// Only offer a measured target within the request's legal domain.
fn retry(input: &str, max: Option<f64>) -> Option<Value> {
    let target = floor_hundredth(max?).min(0.);
    if target < timing::TARGET_LUFS[0] {
        return None;
    }
    let mut req: Value = serde_json::from_str(input).ok()?;
    let props = req.as_object_mut()?;
    props.remove("gain");
    props.remove("overwrite");
    // A retry asks for a target that fits, so it has no use for this.
    props.remove("loudest");
    props.insert("target_lufs".into(), json!(target));
    Some(req)
}

impl Refusal {
    /// Read-only wording: `deliver` adds that nothing was written.
    fn message(&self, req: &Request, max: Option<f64>, layers: &[(String, f64)]) -> String {
        let ceiling = req.ceiling().unwrap_or(timing::DEFAULT_CEILING);
        let loudest = max.map_or(
            "no target fits (no measurable loudness at the largest gain)".into(),
            |m| {
                format!(
                    "the loudest target that fits is {:.2} LUFS (measured {m:.4} at the largest gain the ceiling allows)",
                    floor_hundredth(m)
                )
            },
        );
        match self {
            Refusal::PrintAboveCeiling { peak_dbfs, .. } => {
                let (peak, ceiling) = apart(*peak_dbfs, req.ceiling().unwrap_or(0.));
                format!(
                    "the requested gain is above the ceiling ({ceiling} dBFS sample limit, {:.2} dBTP true peak limit; \
                     estimated sample peak {peak} dBFS); refusing rather than clipping. {loudest}{}",
                    req.true_ceiling(),
                    peaks_note(layers)
                )
            }
            Refusal::TooLoud {
                reached,
                estimated_peak_dbfs,
            } => {
                let target = req.target_lufs.unwrap_or_default();
                let (wanted, got) = apart(target, *reached);
                let (peak, ceiling) = apart(*estimated_peak_dbfs, ceiling);
                format!(
                    "{wanted} LUFS is above the ceiling of {ceiling} dBFS sample peak and {:.2} dBTP true peak \
                     (estimated sample peak {peak} dBFS); at the ceiling the delivery measures {got} LUFS. \
                     With constant gain, {loudest}{}",
                    req.true_ceiling(),
                    peaks_note(layers)
                )
            }
            Refusal::Unreachable { reached, gain_db } => {
                let target = req.target_lufs.unwrap_or_default();
                let reached = reached.map_or("no measurable loudness".into(), |r| {
                    let (_, r) = apart(target, r);
                    format!("{r} LUFS")
                });
                format!(
                    "could not bring the delivery within {LIMIT_LU} LU of {target} LUFS: the closest gain \
                     ({gain_db:.3} dB) measured {reached}, because 400 ms blocks cross the -70 LUFS gate as \
                     the gain changes. Try another target: {loudest}"
                )
            }
            Refusal::NoLoudness => {
                // Only `loudest` can be refused for this without a target.
                let field = if req.target_lufs.is_some() {
                    "target_lufs"
                } else {
                    "loudest"
                };
                format!(
                    "{field} needs a measurable loudness, but no 400 ms block of the \
                     delivery is above -70 LUFS (silent, shorter than 400 ms, or held down by a very low ceiling); omit {field}"
                )
            }
        }
    }

    fn numbers(&self) -> Value {
        match self {
            Refusal::PrintAboveCeiling { peak_dbfs, .. } => json!({"print_peak_dbfs": peak_dbfs}),
            Refusal::TooLoud {
                reached,
                estimated_peak_dbfs,
            } => {
                json!({"lufs_at_ceiling": reached, "estimated_peak_dbfs_at_target": estimated_peak_dbfs})
            }
            Refusal::Unreachable { reached, gain_db } => {
                json!({"closest_lufs": reached, "closest_gain_db": gain_db})
            }
            Refusal::NoLoudness => json!({}),
        }
    }
}

/// The layers that set the peak, for a refusal at the ceiling: what to turn
/// down. Empty when none was measured.
fn peaks_note(layers: &[(String, f64)]) -> String {
    if layers.is_empty() {
        return String::new();
    }
    let list: Vec<String> = layers
        .iter()
        .map(|(layer, dbfs)| format!("{layer} {dbfs:.2} dBFS"))
        .collect();
    format!(
        ". The layers with the highest sample peaks in these frames (after the common trim, \
         before any delivery gain): {}; lowering the loudest of them leaves room",
        list.join(", ")
    )
}

/// Peak of the last `frames` frames, in dBFS (`None` for silence).
fn tail_peak(words: &[[i32; 2]], frames: usize) -> Option<f64> {
    loudness::peak_dbfs(peak(&words[words.len().saturating_sub(frames)..]))
}

fn ending_json(b: &Built) -> Value {
    let (fade, padded) = match b.ending {
        Ending::Fade(f) => (f, 0),
        Ending::Padded(p) => (0, p),
        _ => (0, 0),
    };
    let frames = b.words.len();
    json!({
        "kind": b.ending.name(),
        "fade_frames": fade,
        "fade_seconds": frame_seconds(fade),
        "cut_frames": b.print_frames.saturating_sub(frames),
        "padded_frames": padded,
        // The print's own `tail_risk`, for every ending. It concerns the
        // file only when the print's end is in it (`print`, `padded`); a
        // `fade` or `cut` replaces that end, so then it needs no action.
        "print_tail_audible": b.tail_risk,
        "print_tail_in_file": matches!(b.ending, Ending::Print | Ending::Padded(_)),
        "last_second_peak_dbfs": tail_peak(&b.words, RATE),
        "last_100ms_peak_dbfs": tail_peak(&b.words, RATE / 10),
        "ends_at_zero": b.words.last().is_none_or(|w| *w == [0; 2]),
    })
}

/// Whether any word was multiplied and rounded: a fade or a gain.
fn requantized(b: &Built) -> bool {
    b.gain != 1. || b.reduction.minimum_gain != 1. || matches!(b.ending, Ending::Fade(_))
}

fn level_json(r: &Reading, dbtp: Option<f64>) -> Value {
    json!({"integrated_lufs": r.integrated_lufs, "sample_peak_dbfs": r.sample_peak_dbfs,"true_peak_dbtp":dbtp})
}

pub(crate) fn deliver(file: &Path, out: &Path, input: &str) -> Result<Value, String> {
    let req = Request::parse(input, Use::Deliver)?;
    if out.extension().and_then(|x| x.to_str()) != Some("wav") {
        return Err("choose a new .wav file for the delivery".into());
    }
    // Refuse a bad destination before any synthesis or cache write.
    let output = store::Delivery::check(file, out, req.overwrite.unwrap_or(false))?;
    let project = store::load(file)?;
    let source = file.canonicalize().map_err(|e| e.to_string())?;
    let mut cache = Stems::open(&[&source, &output.path])?;
    let built = build(&project, &mut cache, &req, false).map_err(|e| format!("deliver: {e}"))?;
    if let Some(refusal) = &built.refusal {
        let hint = retry(input, built.max_target_lufs)
            .map(|r| format!("; retry: {r}"))
            .unwrap_or_default();
        return Err(format!(
            "deliver: {}{hint}; nothing written",
            refusal.message(&req, built.max_target_lufs, &built.loudest)
        ));
    }
    let sources = cache.sources();
    let cache_log = cache.finish();
    let mut bytes = Vec::with_capacity(44 + built.words.len() * 6);
    write_wav(&mut bytes, &built.words).map_err(|e| e.to_string())?;
    output.publish(&bytes)?;
    if let Some(line) = cache_log {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    let frames = built.words.len();
    let mut report = json!({
        "ok": true,
        "command": "deliver",
        "seconds": req.seconds,
        "frames": frames,
        "file_seconds": frame_seconds(frames),
        "score_frames": built.score_frames,
        "print_frames": built.print_frames,
        "ending": ending_json(&built),
        "target_lufs": req.target_lufs,
        "gain": built.gain,
        "gain_db": db(built.gain),
        "limiter":req.limiter.unwrap_or(false),
        "gain_reduction_db":-db(built.reduction.minimum_gain),
        "limited_frames":built.reduction.frames,
        "limiter_trim_db":-db(built.reduction.trim) + 0.,
        "integrated_lufs": built.after.integrated_lufs,
        "sample_peak_dbfs": built.after.sample_peak_dbfs,
        "ceiling_dbfs": req.ceiling(),
        "ceiling_dbtp":req.true_ceiling(),
        "true_peak_dbtp":built.true_peak_dbtp,
        "before_gain": level_json(&built.before,built.before_dbtp),
        "requantized": requantized(&built),
        "dither": false,
        "common_trim_db": built.common_trim_db,
        // The same per-marker checks as `fit FILE JSON`: deliver writes the
        // file either way, so read `pass` on each.
        "markers": timing::marker_checks(&req, &project),
        "synthesized": sources["synthesized"],
        "reused": sources["reused"],
        "silent": sources["silent"],
    });
    if req.loudest() {
        report["target_met"] = target_met(&req, &built);
    }
    Ok(report)
}

/// Whether the target was reached; null when `loudest` came without one.
fn target_met(req: &Request, built: &Built) -> Value {
    json!(req.target_lufs.map(|_| built.target_met))
}

/// `fit FILE JSON`: the score against the request. A failed check is a
/// successful command with `pass: false`; only a bad request or project fails.
pub(crate) fn fit_file(file: &Path, input: &str) -> Result<Value, String> {
    let req = Request::parse(input, Use::Check)?;
    let project = store::load(file)?;
    let source = file.canonicalize().map_err(|e| e.to_string())?;
    let mut cache = Stems::open(&[&source])?;
    let built = build(&project, &mut cache, &req, true).map_err(|e| format!("fit: {e}"))?;
    let sources = cache.sources();
    let cache_log = cache.finish();
    let frames = req.frames();
    let mut checks = vec![json!({
        "check": "length",
        "pass": built.print_frames >= frames,
        "frames": frames,
        "score_frames": built.score_frames,
        "print_frames": built.print_frames,
        "score_covers_target": built.score_frames >= frames,
        "ending": ending_json(&built),
    })];
    checks.extend(timing::marker_checks(&req, &project));
    let mut loud = json!({
        "check": "loudness",
        "pass": built.refusal.is_none(),
        "target_lufs": req.target_lufs,
        "ceiling_dbfs": req.ceiling(),
        "ceiling_dbtp":req.true_ceiling(),
        "true_peak_dbtp":built.true_peak_dbtp,
        "before_gain": level_json(&built.before,built.before_dbtp),
        // Measured at the largest gain this ceiling (or the default) allows.
        "max_target_lufs": built.max_target_lufs,
        "limiter":req.limiter.unwrap_or(false),
        "max_target_ceiling_dbfs": built.max_target_ceiling,
        // What sets the peak: turn one of these down to leave room.
        "loudest_layers": built.loudest.iter().map(|(layer, dbfs)| {
            json!({"layer": layer, "peak_dbfs": dbfs})
        }).collect::<Vec<_>>(),
    });
    match &built.refusal {
        None => {
            // Exactly what deliver would write.
            loud["gain"] = json!(built.gain);
            loud["gain_reduction_db"] = json!(-db(built.reduction.minimum_gain));
            loud["limited_frames"] = json!(built.reduction.frames);
            loud["limiter_trim_db"] = json!(-db(built.reduction.trim) + 0.);
            loud["gain_db"] = json!(db(built.gain));
            loud["integrated_lufs"] = json!(built.after.integrated_lufs);
            loud["sample_peak_dbfs"] = json!(built.after.sample_peak_dbfs);
            loud["requantized"] = json!(requantized(&built));
            if req.loudest() {
                loud["target_met"] = target_met(&req, &built);
            }
        }
        Some(refusal) => {
            if let Some(r) = retry(input, built.max_target_lufs) {
                loud["retry"] = r;
            }
            for (k, v) in refusal.numbers().as_object().unwrap() {
                loud[k] = v.clone();
            }
            loud["reason"] = json!(refusal.message(&req, built.max_target_lufs, &built.loudest));
        }
    }
    checks.push(loud);
    let pass = checks.iter().all(|c| c["pass"] == true);
    if let Some(line) = cache_log {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    let (beat, _) = grid(&project);
    let mut report = json!({
        "ok": true,
        "command": "fit",
        "pass": pass,
        "bpm": project.bpm,
        "frames_per_beat": beat,
        "seconds": req.seconds,
        "frames": frames,
        "tolerance_ms": req.tolerance_ms,
        "checks": checks,
        "common_trim_db": built.common_trim_db,
        "synthesized": sources["synthesized"],
        "reused": sources["reused"],
        "silent": sources["silent"],
    });
    if project.clock().variable() {
        report["tempo_map"] = json!(project.tempo_map);
    }
    Ok(report)
}

/// For the `musician` discovery output.
pub(crate) fn catalog() -> Value {
    json!({
        "usage": "deliver FILE OUT.wav JSON",
        "writes": "48 kHz stereo 24-bit WAV, round(seconds × 48000) frames from the print, plus a hidden receipt. Replaces verified unchanged delivery; other regular files require overwrite:true",
        "request": "fit FILE JSON fields: seconds (at most 600), fade_seconds (default 1 or the whole file if shorter; 0 cuts), target_lufs or gain, loudest (default false: constant gain as loud as both ceilings allow, without a target or instead of refusing one that does not fit; target_met says which), ceiling_dbfs (default -1 with a target or loudest), ceiling_dbtp (default -1 always), limiter (default false); markers are checked but never stop delivery",
        "ending": "shorter than the print: a linear fade to exactly zero over fade_seconds; equal: the print with its own 250 ms fade; longer: the print, then digital silence. print_tail_audible repeats the print's tail_risk for every ending; it concerns the file only when print_tail_in_file is true (print, padded), since a fade or cut replaces the print's end",
        "gain": "exact positive linear factor or target_lufs measured after the ending (aim 0.05 LU, at most 0.5 LU for gate jumps). Neither means unity. Optional linked limiting before requantization; no dither",
        "refuses": "levels that cannot fit both ceilings; offers a measured retry request when available, or delivers the loudest that fits with loudest:true. Never clips or wraps",
        "meter": "ITU-R BS.1770-4 integrated loudness, sample peak in dBFS and 32× estimated true peak in dBTP",
        "example": {"seconds": 30, "fade_seconds": 1.5, "target_lufs": -16, "ceiling_dbfs": -1}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize, value: i32) -> Vec<[i32; 2]> {
        (0..n).map(|i| [value, -value + i as i32 % 3]).collect()
    }

    #[test]
    fn endings_are_named_by_length() {
        assert_eq!(Ending::of(100, 100, 10), Ending::Print);
        assert_eq!(Ending::of(120, 100, 10), Ending::Padded(20));
        assert_eq!(Ending::of(90, 100, 10), Ending::Fade(10));
        assert_eq!(Ending::of(90, 100, 0), Ending::Cut);
        assert_eq!(Ending::of(5, 100, 5), Ending::Fade(5));
    }

    #[test]
    fn the_fade_ends_on_exactly_zero_and_leaves_the_rest_alone() {
        let words = ramp(1000, 1_000_000);
        let out = shape(words.clone(), 1000, Ending::Fade(100));
        assert_eq!(out[..900], words[..900]);
        assert_eq!(out[999], [0, 0]);
        // Frame 900 has gain 99/100.
        assert_eq!(out[900][0], 990_000);
        for pair in out[900..].windows(2) {
            assert!(pair[1][0] <= pair[0][0]);
        }
        let cut = shape(words.clone(), 1000, Ending::Cut);
        assert_eq!(cut, words);
        let padded = shape(words.clone(), 1200, Ending::Padded(200));
        assert_eq!(padded[..1000], words[..]);
        assert!(padded[1000..].iter().all(|w| *w == [0; 2]));
        let one = shape(words.clone(), 1000, Ending::Fade(1));
        assert_eq!(one[..999], words[..999]);
        assert_eq!(one[999], [0, 0]);
    }

    #[test]
    fn limits_are_signed_and_asymmetric_at_full_scale() {
        let full = Limits::of(Some(0.));
        assert_eq!((full.positive, full.negative), (8_388_607., 8_388_608.));
        assert_eq!(Limits::of(None), full);
        let half = Limits::of(Some(-6.020_599_913_279_624));
        assert_eq!((half.positive, half.negative), (4_194_304., 4_194_304.));
        assert_eq!(Limits::of(Some(-1.)).positive, 7_476_354.);
        assert!(full.allow((-8_388_608., 8_388_607.)));
        assert!(!full.allow((0., 8_388_608.)));
        assert!(!full.allow((-8_388_609., 0.)));
        assert_eq!(scale(3, 0.5), 2.);
        assert_eq!(scale(-3, 0.5), -2.);
    }

    #[test]
    fn a_gain_to_exactly_full_scale_stops_one_word_short_on_the_positive_side() {
        // Doubling 4,194,304 would give +8,388,608, which a WAV word cannot
        // hold: written as three bytes it would read back as −8,388,608.
        let full = Limits::of(Some(0.));
        let words = vec![[4_194_304, -100], [-4_194_304, 7]];
        assert_eq!(gained(&words, 2., full), None);
        let g = largest_gain(&words, full);
        assert!(g < 2.);
        let out = gained(&words, g, full).unwrap();
        assert_eq!(out[0][0], 8_388_607);
        assert_eq!(out[1][0], -8_388_607);
        // The next gain up would round to +8,388,608.
        assert_eq!(gained(&words, g.next_up(), full), None);
        // The negative side may reach −8,388,608 exactly, not one further.
        let words = vec![[4_194_303, 0], [-4_194_304, 0]];
        assert_eq!(
            gained(&words, 2., full).unwrap(),
            [[8_388_606, 0], [-8_388_608, 0]]
        );
        assert_eq!(gained(&[[0, -4_194_305]], 2., full), None);
        assert_eq!(
            largest_gain(&[[0, -4_194_305]], full) * 4_194_305.,
            8_388_608.5f64.next_down()
        );
        // Through the whole search: a target that would need the wrapping gain.
        let tone: Vec<[i32; 2]> = (0..96_000)
            .map(|i| {
                let x = (4_194_304. * (i as f64 * 0.05).sin()).round() as i32;
                [x, x]
            })
            .collect();
        // Its loudness at a gain of 2, before rounding: what the target asks for.
        let at_two = loudness::measure(
            tone.iter()
                .map(|w| w.map(|x| 2. * f64::from(x) / FULL_SCALE)),
        );
        let target = at_two.integrated_lufs.unwrap();
        assert_eq!(extremes(&tone).1, 4_194_304.);
        let f = finish(
            tone.clone(),
            tone.len(),
            Ending::Print,
            Some(target),
            Some(0.),
            0.,
            false,
        );
        assert_eq!(f.refusal, None);
        let (low, high) = extremes(&f.words);
        assert!(high <= 8_388_607. && low >= -8_388_608., "{low} {high}");
        let mut bytes = vec![];
        write_wav(&mut bytes, &f.words).unwrap();
        assert_eq!(loudness::measure_words(&f.words), f.after);
    }

    fn tone(seconds: f64, amp: f64) -> Vec<[i32; 2]> {
        (0..(seconds * 48_000.) as usize)
            .map(|i| {
                let x = (amp * FULL_SCALE * (i as f64 * 0.05).sin()).round() as i32;
                [x, x]
            })
            .collect()
    }

    #[test]
    fn delivery_true_peak_refuses_intersample_tone() {
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
        let n = 19200;
        for channel in 0..2 {
            let words: Vec<_> = (0..n)
                .map(|i| {
                    let ramp = 0.5 - 0.5 * (PI * i.min(n - 1 - i).min(480) as f64 / 480.).cos();
                    let wave = (FRAC_PI_2 * i as f64 + FRAC_PI_4).sin();
                    let mut frame = [0; 2];
                    frame[channel] = (1.2 * wave * ramp * FULL_SCALE).round() as i32;
                    frame
                })
                .collect();
            assert!(Limits::of(Some(-1.)).allow(extremes(&words)));
            let f = finish(words, n, Ending::Print, None, None, -1., false);
            assert!(
                f.refusal.is_some(),
                "12 kHz: sample peak below -1 dBFS, reconstructed amplitude 1.2"
            );
        }
    }

    #[test]
    fn delivery_scans_unity_once() {
        let words = tone(1., 0.1);
        let before = loudness::measure_words(&words);
        assert!(before.integrated_lufs.is_some());
        LOUDNESS_SCANS.set(0);
        let f = finish(
            words.clone(),
            words.len(),
            Ending::Print,
            None,
            None,
            -1.,
            false,
        );
        assert_eq!((f.words, f.gain, f.refusal), (words, 1., None));
        assert_eq!((f.before, f.after), (before, before));
        assert_eq!(LOUDNESS_SCANS.get(), 1);
        assert_eq!(f.max_target_lufs, None);
    }

    #[test]
    fn delivery_scans_first_try_target_twice() {
        let words = tone(1., 0.1);
        let before = loudness::measure_words(&words);
        let target = -23.;
        let gain = gain_of(target - before.integrated_lufs.unwrap());
        let limits = Limits::of(Some(-1.));
        let expected = gained(&words, gain, limits).unwrap();
        let after = loudness::measure_words(&expected);
        assert!((after.integrated_lufs.unwrap() - target).abs() <= AIM_LU);
        LOUDNESS_SCANS.set(0);
        let f = finish(
            words.clone(),
            words.len(),
            Ending::Print,
            Some(target),
            Some(-1.),
            -1.,
            false,
        );
        assert_eq!((&f.words, f.gain, f.refusal), (&expected, gain, None));
        assert_eq!((f.before, f.after), (before, after));
        assert_eq!(LOUDNESS_SCANS.get(), 2);
        assert_eq!(f.max_target_lufs, None);

        // Fit still reports the measured maximum even when the same target passes.
        LOUDNESS_SCANS.set(0);
        let fit = finish(
            words.clone(),
            words.len(),
            Ending::Print,
            Some(target),
            Some(-1.),
            -1.,
            true,
        );
        assert_eq!((fit.words, fit.gain, fit.refusal), (expected, gain, None));
        assert_eq!((fit.before, fit.after), (before, after));
        assert_eq!(LOUDNESS_SCANS.get(), 3);
        let max_gain =
            largest_gain(&words, limits).min((gain_of(-1.) - 2. / FULL_SCALE) / true_peak(&words));
        let at_max = gained(&words, max_gain, limits).unwrap();
        let max = loudness::measure_words(&at_max).integrated_lufs;
        assert!(max.is_some_and(|m| m > target));
        assert_eq!(fit.max_target_lufs, max);
    }

    #[test]
    fn a_target_is_met_within_a_twentieth_of_a_lu() {
        let words = tone(3., 0.1);
        let frames = words.len();
        for target in [-30., -23., -16.5, -12.] {
            let f = finish(
                words.clone(),
                frames,
                Ending::Print,
                Some(target),
                Some(-0.1),
                -0.1,
                false,
            );
            assert_eq!(f.refusal, None, "{target}");
            let got = f.after.integrated_lufs.unwrap();
            assert!((got - target).abs() <= AIM_LU, "{target}: {got}");
            assert_eq!(loudness::measure_words(&f.words), f.after);
        }
        // No target: the same words, no gain.
        let f = finish(words.clone(), frames, Ending::Print, None, None, -1., false);
        assert_eq!((f.words, f.gain, f.refusal), (words.clone(), 1., None));
        assert_eq!(f.before, f.after);
    }

    #[test]
    fn too_loud_is_refused_with_a_loudest_target_that_is_measured_and_reachable() {
        let words = tone(3., 0.5); // peak about -6 dBFS
        let frames = words.len();
        let f = finish(
            words.clone(),
            frames,
            Ending::Print,
            Some(0.),
            Some(-1.),
            -1.,
            false,
        );
        let Some(Refusal::TooLoud {
            reached,
            estimated_peak_dbfs,
        }) = f.refusal
        else {
            panic!("{:?}", f.refusal);
        };
        assert!(estimated_peak_dbfs > -1.);
        let max = f.max_target_lufs.unwrap();
        assert_eq!(reached, max);
        // The measured maximum, and the rounded value the message gives, deliver.
        for ask in [max, floor_hundredth(max)] {
            let f = finish(
                words.clone(),
                frames,
                Ending::Print,
                Some(ask),
                Some(-1.),
                -1.,
                false,
            );
            assert_eq!(f.refusal, None, "{ask}");
            assert!(extremes(&f.words).1 <= Limits::of(Some(-1.)).positive);
            assert!((f.after.integrated_lufs.unwrap() - ask).abs() <= AIM_LU);
        }
        // No target, but the print itself is over an explicit ceiling.
        let f = finish(
            words.clone(),
            frames,
            Ending::Print,
            None,
            Some(-12.),
            -12.,
            false,
        );
        let cap = Limits::of(Some(-12.));
        let at_max = gained(&words, largest_gain(&words, cap), cap).unwrap();
        let max = loudness::measure_words(&at_max).integrated_lufs;
        assert!(max.is_some());
        assert_eq!(f.max_target_lufs, max);
        assert!(
            matches!(f.refusal, Some(Refusal::PrintAboveCeiling { max_lufs, .. }) if max_lufs == max)
        );
        // Silence has no loudness to aim at.
        let f = finish(
            vec![[0; 2]; 48_000],
            48_000,
            Ending::Print,
            Some(-20.),
            Some(-1.),
            -1.,
            false,
        );
        assert_eq!(f.refusal, Some(Refusal::NoLoudness));
        assert_eq!(f.max_target_lufs, None);
    }

    /// 2 s at about −64 LUFS, then 8 s about 8 dB quieter: below the −70 LUFS
    /// gate as it is, inside it once a gain lifts the whole file.
    fn near_the_gate() -> Vec<[i32; 2]> {
        let mut words = tone(2., 0.000_6);
        words.extend(tone(8., 0.000_24));
        words
    }

    #[test]
    fn quiet_material_near_the_gate_is_measured_not_extrapolated() {
        let words = near_the_gate();
        let frames = words.len();
        let before = loudness::measure_words(&words).integrated_lufs.unwrap();
        // One extrapolated gain would land well short: the quiet part joins
        // the measurement once lifted.
        let naive = gained(&words, gain_of(-20. - before), Limits::of(None)).unwrap();
        let naive = loudness::measure_words(&naive).integrated_lufs.unwrap();
        assert!(
            naive < -20.5,
            "the fixture must defeat extrapolation: {naive}"
        );
        for target in [-30., -20., -14.] {
            let f = finish(
                words.clone(),
                frames,
                Ending::Print,
                Some(target),
                Some(-1.),
                -1.,
                false,
            );
            assert_eq!(f.refusal, None, "{target}");
            let got = f.after.integrated_lufs.unwrap();
            assert!((got - target).abs() <= AIM_LU, "{target}: {got}");
            assert_eq!(loudness::measure_words(&f.words), f.after);
        }
        // The reported loudest target is reachable, exactly and rounded down.
        let max = finish(words.clone(), frames, Ending::Print, None, None, -1., true)
            .max_target_lufs
            .unwrap();
        for ask in [max, floor_hundredth(max)] {
            let f = finish(
                words.clone(),
                frames,
                Ending::Print,
                Some(ask),
                Some(-1.),
                -1.,
                false,
            );
            assert_eq!(f.refusal, None, "{ask}");
        }
        // Above it: refused, with the same measured maximum.
        let f = finish(
            words.clone(),
            frames,
            Ending::Print,
            Some(max + 0.5),
            Some(-1.),
            -1.,
            false,
        );
        assert!(matches!(f.refusal, Some(Refusal::TooLoud { reached, .. }) if reached == max));
    }

    #[test]
    fn refusals_print_levels_that_differ() {
        let (a, b) = apart(-1.998, -2.);
        assert_ne!(a, b);
        assert_eq!((a.as_str(), b.as_str()), ("-1.998", "-2.000"));
        assert_eq!(apart(-0.23, -1.), ("-0.23".into(), "-1.00".into()));
        assert_eq!(floor_hundredth(-17.2351), -17.24);
    }

    fn request(json: &str) -> Request {
        Request::parse(json, Use::Deliver).unwrap()
    }

    /// A refusal at a target below the loudest that fits (a jump over the
    /// −70 LUFS gate) must stay a refusal: loudest never goes past the target.
    #[test]
    fn loudest_never_goes_past_the_target() {
        let words = tone(1., 0.1);
        let mut f = finish(
            words.clone(),
            words.len(),
            Ending::Print,
            None,
            Some(-1.),
            -1.,
            false,
        );
        let refusal = Refusal::Unreachable {
            reached: None,
            gain_db: 0.,
        };
        f.refusal = Some(refusal);
        let req = request(r#"{"seconds":1,"target_lufs":-40,"loudest":true}"#);
        assert!(!fall_back_to_loudest(&mut f, &req));
        assert!(f.refusal.is_some());
        assert_eq!((f.words, f.gain), (words, 1.));
    }

    #[test]
    fn loudest_holds_the_true_peak_between_samples() {
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
        let words: Vec<_> = (0..48_000)
            .map(|i| {
                let wave = (FRAC_PI_2 * f64::from(i) + FRAC_PI_4).sin();
                [(0.1 * wave * FULL_SCALE).round() as i32; 2]
            })
            .collect();
        let mut f = finish(
            words.clone(),
            words.len(),
            Ending::Print,
            None,
            Some(-1.),
            -1.,
            false,
        );
        let req = request(r#"{"seconds":1,"loudest":true}"#);
        assert!(fall_back_to_loudest(&mut f, &req));
        assert_eq!(f.refusal, None);
        let peak = true_peak(&f.words);
        assert!(peak <= gain_of(-1.) && db(peak) > -1.001, "{}", db(peak));
        // The true peak bound it, well under the sample ceiling.
        assert!(db(f64::from(super::peak(&f.words)) / FULL_SCALE) < -3.);
        assert_eq!(f.after, loudness::measure_words(&f.words));
    }
}
