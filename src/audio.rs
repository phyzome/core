//! Offline renderer. A stem owns its effects; the mix is the sum of the actual
//! 24-bit words. At most two unquantized layers are resident at a time: the
//! one being summed and the one the fetch thread holds (three in the cache's
//! verify mode, which keeps a cached copy beside the fresh synthesis), and
//! those that `ahead` makes meanwhile, which have a limit of their own.
use crate::{
    control::{Cursor, Param},
    model::{Duck, Layer, Project},
};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

mod ahead;
#[cfg(not(target_arch = "wasm32"))]
mod audition;
#[cfg_attr(target_arch = "wasm32", path = "audio/web/stems.rs")]
mod cache;
#[cfg(not(target_arch = "wasm32"))]
mod deliver;
mod effects;
#[cfg(not(target_arch = "wasm32"))]
mod levels;
pub mod live;
// The browser's stem store, compiled natively so that its tests run.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(dead_code)]
#[path = "audio/web/stems.rs"]
mod web_stems;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use levels::levels;
#[cfg(not(target_arch = "wasm32"))]
mod preview;
mod processing;
mod voices;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use audition::{audition, audition_catalog, prepare};
pub(crate) use cache::Stems;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use cache::{catalog as cache_catalog, command as cache_command};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use deliver::{catalog as deliver_catalog, deliver, fit_file};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use preview::{preview, preview_catalog};

const RATE: usize = 48_000;
const INSTRUMENT_TAIL_SECONDS: usize = 4;
const PCM: f32 = 8_388_608.;
const LIMIT: f32 = 0.94;
type Stereo = [f32; 2];

fn automation(layer: &Layer, frames: usize, beat: f64) -> Vec<f32> {
    let mut values = Vec::with_capacity(frames);
    let mut value = layer.automation.first().map_or(0.5, |p| p.value);
    for p in &layer.automation {
        let count = (p.beat * beat).round() as usize - values.len();
        for i in 0..count {
            values.push((value + (p.value - value) * i as f64 / count as f64) as f32);
        }
        value = p.value;
    }
    values.resize(frames, value as f32);
    values
}

// Independent random streams: adding/muting a different part can't retune this one.
fn layer_seed(layer: &Layer, seed: u64) -> u64 {
    layer
        .id
        .bytes()
        .fold(seed, |s, b| (s ^ b as u64).wrapping_mul(0x100000001b3))
}

/// A layer that makes no sound at all. The stem cache skips these too.
pub(crate) fn silent(layer: &Layer, beat: f64) -> bool {
    idle(layer) || (layer.gain == 0. && !Cursor::new(layer, beat).active(Param::Gain))
}

/// Muted, or with nothing to play: at no gain a layer is silent, not idle.
fn idle(layer: &Layer) -> bool {
    layer.mute
        || (layer.voice != "group"
            && layer.continuous.is_none()
            && layer.notes.is_empty()
            && layer.clips.is_empty())
}

/// Recordings, or a group, without echoes or lanes: nothing rings on.
fn dry(layer: &Layer) -> bool {
    layer.space == 0. && layer.lanes.is_empty() && layer.gestures.is_empty()
}

/// Whether a layer is not heard in the mix, through its group's fault or its own.
pub(crate) fn unheard(project: &Project, layer: &Layer, beat: f64) -> bool {
    silent(layer, beat) || project.group_of(layer).is_some_and(|g| silent(g, beat))
}

fn layer_audio(
    layer: &Layer,
    frames: usize,
    beat: f64,
    seed: u64,
) -> (Vec<Stereo>, effects::Meters) {
    let mut audio = vec![[0.; 2]; frames];
    if silent(layer, beat) {
        return (audio, effects::Meters::default());
    }
    let curve = automation(layer, frames, beat);
    let seed = layer_seed(layer, seed);
    if layer.voice == "audio" {
        recordings(&mut audio, layer, beat);
        tilt(&mut audio, layer, curve);
    // `perform` also serves layers that do not need the scheduler. Asking both
    // keeps a new reason to schedule from being lost on the plain path.
    } else if voices::needs_scheduler(layer)
        || layer.performance.is_some()
        || !layer.lanes.is_empty()
        || !layer.gestures.is_empty()
    {
        voices::perform(&mut audio, &curve, layer, beat, seed);
    } else {
        for note in &layer.notes {
            let start = (note.beat * beat).round() as usize;
            let end = ((note.beat + note.len) * beat).round() as usize;
            voices::sound(
                &mut audio[start..],
                &curve[start..],
                layer,
                note,
                end - start,
                seed ^ (start as u64 * 128 + note.key as u64),
                start,
            );
        }
    }
    if let Some(mut bed) = voices::Bed::new(layer, frames) {
        let mut cursor = Cursor::new(layer, beat).follow_only(|p| {
            matches!(
                p,
                Param::NoiseLowpassHz | Param::NoiseHighpassHz | Param::NoiseResonance
            )
        });
        for (i, frame) in audio[..bed.end].iter_mut().enumerate() {
            cursor.advance();
            bed.tick(frame, i, &cursor);
        }
    }
    if layer.voice == "poly" && layer.space > 0. {
        voices::chorus(&mut audio, layer.space as f32);
    }
    let meters = effects::finish(&mut audio, layer, beat);
    (audio, meters)
}

/// The clips of a layer, added up, before its tone and its effects.
fn recordings(audio: &mut [Stereo], layer: &Layer, beat: f64) {
    for clip in &layer.clips {
        let (start, a, b, len) = clip.bounds(beat);
        let input = &clip.samples[a..b];
        let transformed = clip.transformed().then(|| clip.transform(input, len));
        let fast = (clip.speed > 1.).then(|| crate::resample::Tape::new(clip.speed));
        let sample = |i: usize| input[if clip.reverse { input.len() - 1 - i } else { i }];
        let fade = |n: usize, seconds: f64| {
            if seconds == 0. {
                1.
            } else {
                (n as f64 / (seconds * RATE as f64)).min(1.)
            }
        };
        for (n, frame) in audio[start..start + len].iter_mut().enumerate() {
            let gain =
                (clip.gain * fade(n, clip.fade_in) * fade(len - 1 - n, clip.fade_out)) as f32;
            if let Some(out) = &transformed {
                // Signal path: the indexed loop is kept as written so the arithmetic is unchanged.
                #[allow(clippy::needless_range_loop)]
                for ch in 0..2 {
                    frame[ch] += gain * out[n][ch];
                }
                continue;
            }
            let offset = clip.tape_offset.unwrap_or(0);
            let pos = (offset + n) as f64 * clip.speed - (offset as f64 * clip.speed).floor();
            if let Some(tape) = &fast {
                let j = pos as usize;
                let at = if clip.reverse {
                    (b - 1).saturating_sub(j)
                } else {
                    (a + j).min(clip.samples.len() - 1)
                };
                let x = tape.at(&clip.samples, at, pos.fract(), clip.reverse);
                for ch in 0..2 {
                    frame[ch] += gain * x[ch];
                }
                continue;
            }
            let j = (pos as usize).min(input.len() - 1);
            let x = sample(j);
            let y = sample((j + 1).min(input.len() - 1));
            for ch in 0..2 {
                frame[ch] += gain * (x[ch] + (y[ch] - x[ch]) * pos.fract() as f32);
            }
        }
    }
}

/// The `tone` of recordings and groups: 0.5 leaves every sample as it is.
fn tilt(audio: &mut [Stereo], layer: &Layer, curve: Vec<f32>) {
    let mut low = [0.; 2];
    for (frame, value) in audio.iter_mut().zip(curve) {
        tilt_frame(frame, layer, value, &mut low);
    }
}

fn tilt_frame(frame: &mut Stereo, layer: &Layer, value: f32, low: &mut Stereo) {
    let tone = (layer.tone as f32 + value - 0.5).clamp(0., 1.) * 2. - 1.;
    for ch in 0..2 {
        low[ch] += 0.12 * (frame[ch] - low[ch]);
        frame[ch] += tone * (frame[ch] - low[ch]);
    }
}

/// A group before its own duck: its layers, each finished and ducked as it
/// would be alone, added up and sent through the group's effects. One layer at
/// a time, so a group costs one more buffer however many layers it holds.
fn group_audio(
    project: &Project,
    cache: &mut Stems,
    group: &Layer,
    frames: usize,
    beat: f64,
    pass: usize,
) -> io::Result<(Vec<Stereo>, effects::Meters)> {
    let mut sum = vec![[0f32; 2]; frames];
    if silent(group, beat) {
        return Ok((sum, effects::Meters::default()));
    }
    for layer in &project.layers {
        if layer.group.as_ref() != Some(&group.id) {
            continue;
        }
        let (audio, _) = ducked(project, cache, layer, frames, beat, pass)?;
        for (total, x) in sum.iter_mut().zip(&audio) {
            total[0] += x[0];
            total[1] += x[1];
        }
    }
    tilt(&mut sum, group, automation(group, frames, beat));
    let meters = effects::finish(&mut sum, group, beat);
    Ok((sum, meters))
}

/// A group's peak per second, for `levels`: before its own duck, like any layer.
fn group_outline(
    project: &Project,
    cache: &mut Stems,
    group: &Layer,
    frames: usize,
    beat: f64,
) -> io::Result<Vec<Stereo>> {
    let (audio, _) = group_audio(project, cache, group, frames, beat, 1)?;
    let peak = |second: &[Stereo]| {
        second.iter().fold([0f32; 2], |top, x| {
            [top[0].max(x[0].abs()), top[1].max(x[1].abs())]
        })
    };
    Ok(audio.chunks(RATE).map(peak).collect())
}

/// One layer as the mix, or its group, hears it.
fn ducked(
    project: &Project,
    cache: &mut Stems,
    layer: &Layer,
    frames: usize,
    beat: f64,
    pass: usize,
) -> io::Result<(Vec<Stereo>, effects::Meters)> {
    // Cache un-ducked audio only: the key of the bed need not depend on the
    // other layer. Reading a pre-duck key also makes reciprocal sends finite.
    let mut bed = if layer.voice == "group" {
        group_audio(project, cache, layer, frames, beat, pass)?
    } else {
        cache.layer_audio(layer, frames, beat, project.seed, pass)?
    };
    if let Some(d) = &layer.duck {
        let mut keys = Vec::new();
        for id in d.triggers() {
            let key = project.layers.iter().find(|l| l.id == *id);
            keys.push(key.ok_or_else(|| io::Error::other("unknown duck layer"))?);
        }
        if let Some(ms) = d.length_ms {
            // One that is muted itself, or at no gain, triggers nothing.
            let strikes = strikes(&keys, beat, |key| !silent(key, beat));
            duck_for(&mut bed.0, &strikes, ms, d);
        } else {
            // A trigger before its own duck: what the cache keeps for its stem,
            // so no trigger is made again for each layer it ducks.
            let (mut side, _) = cache.layer_audio(keys[0], frames, beat, project.seed, pass)?;
            for key in &keys[1..] {
                let (more, _) = cache.layer_audio(key, frames, beat, project.seed, pass)?;
                for (a, b) in side.iter_mut().zip(more) {
                    *a = [a[0].abs().max(b[0].abs()), a[1].abs().max(b[1].abs())];
                }
            }
            duck(&mut bed.0, &side, d);
        }
    }
    Ok(bed)
}

fn wav<T: Copy + Into<f64>>(path: &Path, samples: &[[T; 2]]) -> io::Result<File> {
    let mut out = BufWriter::with_capacity(65536, File::create(path)?);
    write_wav(&mut out, samples)?;
    out.into_inner().map_err(io::IntoInnerError::into_error)
}

/// The signed 24-bit range a WAV word can hold.
const MIN_WORD: f64 = -8_388_608.;
const MAX_WORD: f64 = 8_388_607.;

/// One audio stem is also the mix. All valid signed PCM24 words of it are
/// preserved, including -8388608, but never positive 8388608.
fn one_recording(project: &Project) -> bool {
    project.layers.len() == 1 && project.layers[0].voice == "audio"
}

/// The only place samples become file words. Each must already be a whole
/// number in the signed 24-bit range: anything else is an error, so no command
/// can wrap a sample (keeping the low three bytes of +8,388,608 would write
/// −8,388,608). Valid words are written exactly as before.
fn write_wav<T: Copy + Into<f64>>(out: &mut impl Write, samples: &[[T; 2]]) -> io::Result<()> {
    let bytes = samples.len() as u32 * 6;
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + bytes).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&(RATE as u32).to_le_bytes())?;
    out.write_all(&(RATE as u32 * 6).to_le_bytes())?;
    out.write_all(&6u16.to_le_bytes())?;
    out.write_all(&24u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&bytes.to_le_bytes())?;
    let mut block = Vec::with_capacity(3 * 8192);
    for (i, sample) in samples.iter().flatten().enumerate() {
        let x: f64 = (*sample).into();
        if !((MIN_WORD..=MAX_WORD).contains(&x) && x.fract() == 0.) {
            return Err(io::Error::other(format!(
                "sample {x} at frame {} is not a signed 24-bit word; refusing to wrap or truncate it",
                i / 2
            )));
        }
        let [a, b, c, _] = (x as i32).to_le_bytes();
        block.extend_from_slice(&[a, b, c]);
        if block.len() == 3 * 8192 {
            out.write_all(&block)?;
            block.clear();
        }
    }
    out.write_all(&block)?;
    out.flush()
}

/// Write to an empty staging directory. Validate IDs and resource bounds before
/// allocating or opening any files. Uncached, as in v0.3.
pub fn render(project: &Project, out: &Path) -> Result<(), String> {
    render_metered(project, out, &mut Stems::off()).map(|_| ())
}

#[derive(serde::Serialize)]
pub(crate) struct Report {
    common_trim_db: f32,
    stems: BTreeMap<String, effects::Meters>,
    tail_risk: bool,
    advice: &'static str,
    /// Each stem's largest word magnitude as written (after the common trim).
    /// Not part of the `PHYZOME_METERS` line, which keeps its keys.
    #[serde(skip)]
    stem_peaks: BTreeMap<String, f32>,
    /// With a common trim: the stems' and the mix's peak words before it.
    #[serde(skip)]
    before_trim: Option<(BTreeMap<String, f32>, f32)>,
}

impl Report {
    /// Each layer's stem sample peak in dBFS (null for a silent stem), in
    /// score order: `render`'s `stems[].peak_dbfs`.
    pub(crate) fn stem_peak_dbfs(&self, layer: &str) -> Option<f64> {
        self.stem_peaks
            .get(layer)
            .and_then(|p| crate::loudness::peak_dbfs(*p as u32))
    }

    /// With a common trim, the stems with the highest peaks before it (at
    /// most three, loudest first) and the mix's peak before it, in dBFS
    /// (above zero where they passed full scale). Empty and `None` without.
    pub(crate) fn before_trim(&self) -> (Vec<(String, f64)>, Option<f64>) {
        match &self.before_trim {
            None => (vec![], None),
            Some((stems, mix)) => (loudest(stems, 3), crate::loudness::peak_dbfs(*mix as u32)),
        }
    }
}

/// The `n` highest peaks (words) as dBFS, loudest first; ties by name.
fn loudest(peaks: &BTreeMap<String, f32>, n: usize) -> Vec<(String, f64)> {
    let mut all: Vec<(String, f64)> = peaks
        .iter()
        .filter_map(|(id, p)| crate::loudness::peak_dbfs(*p as u32).map(|d| (id.clone(), d)))
        .collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    all.truncate(n);
    all
}

pub(crate) fn render_metered(
    project: &Project,
    out: &Path,
    cache: &mut Stems,
) -> Result<Report, String> {
    project.validate()?;
    if fs::read_dir(out)
        .map_err(|e| e.to_string())?
        .next()
        .is_some()
    {
        return Err("expected an empty audio staging directory".into());
    }
    render_wavs(project, out, cache).map_err(|e| format!("render WAV: {e}"))
}

fn render_wavs(project: &Project, out: &Path, cache: &mut Stems) -> io::Result<Report> {
    let stems = out.join("stems");
    fs::create_dir(&stems)?;
    // Start each file's write to disk while the next layer is mixed: syncing
    // dominated a cached print. The export is still synced and fingerprinted
    // file by file before publishing. Any early sync error fails the render,
    // since a later fsync may not report it again.
    let mut syncs = vec![];
    let mut sync = |file: File| {
        // If no thread can be started, the fingerprint pass still syncs.
        if let Ok(handle) = std::thread::Builder::new().spawn(move || file.sync_all()) {
            syncs.push(handle);
        }
    };
    let print = print_words(project, cache, |layer, audio, _pass| {
        sync(wav(&stems.join(format!("{}.wav", layer.id)), audio)?);
        Ok(())
    })?;
    sync(wav(&out.join("mix.wav"), &print.mix)?);
    for handle in syncs {
        handle
            .join()
            .map_err(|_| io::Error::other("sync thread panicked"))??;
    }
    Ok(print.report)
}

/// The words of `mix.wav`, without writing any file.
pub(crate) fn mix(project: &Project, cache: &mut Stems) -> Result<Vec<[f64; 2]>, String> {
    project.validate()?;
    print_words(project, cache, |_, _, _| Ok(()))
        .map(|print| print.mix)
        .map_err(|e| format!("render: {e}"))
}

/// The bytes of `mix.wav` for those words.
pub(crate) fn mix_file(words: &[[f64; 2]]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(44 + words.len() * 6);
    write_wav(&mut bytes, words).map_err(|e| e.to_string())?;
    Ok(bytes)
}

struct Print {
    mix: Vec<[f64; 2]>,
    gain: f32,
    report: Report,
}

/// The common trim in dB, as reported. Only reported: the samples use `gain`.
///
/// On Linux this goes through the 64-bit `log10` and rounds to `f32`, instead
/// of calling `f32::log10`. glibc 2.43 gave `log10f` a new symbol version, and
/// that one call would make the Linux binary need glibc 2.43 rather than 2.34.
/// With glibc 2.43 both give the same bits for every `f32`
/// (`trim_db_is_unchanged_for_every_f32`, run with `--ignored`), so no
/// reported figure differs from `f32::log10`'s. Other targets keep
/// `f32::log10` exactly.
fn trim_db(gain: f32) -> f32 {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let log = match gain.to_bits() {
        // The one f32 (about 6.3e-30) where rounding twice misses: its exact
        // log10 lies just under the halfway point of two neighbouring f32
        // values, the f64 result lands exactly on it, and ties-to-even goes
        // the wrong way. This is the correctly rounded value, which glibc
        // 2.43's `log10f` returns.
        0x0EFE_EE7A => f32::from_bits(0xC1E9_9D23),
        _ => f64::from(gain).log10() as f32,
    };
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let log = gain.log10();
    20. * log
}

pub(crate) fn tail_seconds(project: &Project) -> usize {
    // An effect that is off rings on no longer than one that is not there.
    let project = &*project.sounding();
    let dry_audio = !project.layers.is_empty()
        && project
            .layers
            .iter()
            .all(|l| matches!(l.voice.as_str(), "audio" | "group") && dry(l));
    if dry_audio {
        0
    } else {
        INSTRUMENT_TAIL_SECONDS
    }
}

/// Frames per beat and total print length, including any instrument tail.
pub(crate) fn grid(project: &Project) -> (f64, usize) {
    let beat = 60. * RATE as f64 / project.bpm;
    (
        beat,
        project.clock().frame(project.beats) + tail_seconds(project) * RATE,
    )
}

/// The renderer's frames per beat for a project.
#[cfg(test)]
pub(crate) fn frames_per_beat(project: &Project) -> f64 {
    grid(project).0
}

// A preview needs exactly the same whole-score trim and integer stem sum.
// A retry replaces any first-pass stem handed to the sink, which is told the
// pass. The cache returns exactly what `layer_audio` would, so the second pass
// reads the pre-trim audio back instead of synthesizing it again.
fn print_words(
    project: &Project,
    cache: &mut Stems,
    mut stem: impl FnMut(&Layer, &[Stereo], usize) -> io::Result<()>,
) -> io::Result<Print> {
    if project
        .layers
        .iter()
        .flat_map(|l| &l.clips)
        .any(|c| c.bounds(0.).2 > c.samples.len())
    {
        return Err(io::Error::other(
            "unresolved audio source; load the project with its audio directory",
        ));
    }
    let (beat, frames) = grid(project);
    let scheduled = project.scheduled();
    cache.leave_room(crate::model::print_bytes(
        &project.layers,
        project.clock().frames(project.beats),
    ));
    // Keep integer precision even if several hot stems cancel at the end.
    let single_audio = one_recording(project);
    let mut mix = vec![[0f64; 2]; frames];
    let mut gain = 1.;
    // The first pass's stem peaks and mix peak, when they forced a trim.
    let mut before_trim = None;
    // Never bring a quiet mix up. Only if a file would overload, repeat with
    // one common trim, leaving a margin for rounding on the second pass.
    for pass in 1..=2 {
        let mut peak = 0f32;
        let mut signed_ok = single_audio;
        let mut readings = BTreeMap::new();
        let mut stem_peaks = BTreeMap::new();
        mix.fill([0.; 2]);
        each_layer(&scheduled, cache, frames, beat, pass, |layer, audio| {
            let (mut audio, meters) = audio;
            readings.insert(layer.id.clone(), meters);
            // This stem's own peak word: the same one comparison per sample
            // as a running peak over every stem, which is its maximum.
            let mut top = 0f32;
            for (x, sum) in audio.iter_mut().flatten().zip(mix.iter_mut().flatten()) {
                *x = (*x * gain * PCM).round();
                if !x.is_finite() {
                    return Err(io::Error::other(format!(
                        "non-finite sample in {}",
                        layer.id
                    )));
                }
                top = top.max(x.abs());
                if single_audio && !((MIN_WORD as f32)..=(MAX_WORD as f32)).contains(x) {
                    signed_ok = false;
                }
                *sum += f64::from(*x);
            }
            peak = peak.max(top);
            stem_peaks.insert(layer.id.clone(), top);
            if signed_ok || peak <= LIMIT * PCM {
                stem(layer, &audio, pass)?;
            }
            Ok(())
        })?;
        let mut mix_peak = 0f32;
        for x in mix.iter().flatten() {
            mix_peak = mix_peak.max(x.abs() as f32);
        }
        peak = peak.max(mix_peak);
        if signed_ok || peak <= LIMIT * PCM {
            return Ok(Print {
                mix,
                gain,
                report: Report {
                    common_trim_db: trim_db(gain),
                    tail_risk: readings.values().any(|m| m.last_2s_peak >= 0.0001),
                    stems: readings,
                    advice: if frames == project.clock().frame(project.beats) {
                        "Dry audio only: no added tail."
                    } else {
                        "Fixed 4 s tail. Pad the score with silent beats to check for later echoes."
                    },
                    stem_peaks,
                    before_trim,
                },
            });
        }
        if !peak.is_finite() {
            return Err(io::Error::other("non-finite mix peak"));
        }
        before_trim = Some((stem_peaks, mix_peak));
        gain = 0.93 * PCM / peak;
    }
    Err(io::Error::other("mix exceeds safe range"))
}

/// Hand the pre-trim audio of every stem (each layer outside a group, and each
/// group) to `add`, in score order. A second thread
/// fetches the next layer (from the cache, or by synthesis) while `add` works
/// on this one, so reading and synthesis overlap quantizing and summing. The
/// order, and so every sum, peak and sink call, is the same as fetching one by
/// one. At most two unquantized layers are resident (three in verify mode,
/// which compares a cached copy with a fresh synthesis), and one more while a
/// group adds up. After an error in
/// `add`, the fetch thread finishes the layer it is working on (it may be
/// synthesizing it) before this returns. Without a thread, one by one.
///
/// Helpers synthesize the layers that the cache does not hold ahead of the
/// fetch thread, which still asks for them, and stores them, one by one. After
/// an error they too finish what they are making. The browser has no threads,
/// and its cache asks for no help.
fn each_layer(
    project: &Project,
    cache: &mut Stems,
    frames: usize,
    beat: f64,
    pass: usize,
    mut add: impl FnMut(&Layer, (Vec<Stereo>, effects::Meters)) -> io::Result<()>,
) -> io::Result<()> {
    // Layers in a group reach the mix inside it.
    let layers = || project.layers.iter().filter(|l| l.group.is_none());
    let fetch =
        |cache: &mut Stems, layer: &Layer| ducked(project, cache, layer, frames, beat, pass);
    let asked = layers().flat_map(|l| ahead::requests(project, l, beat));
    let missing: Vec<&Layer> = cache.missing(asked, frames, beat, project.seed);
    let helpers = ahead::helpers(&missing, frames);
    let ahead = (missing.len() > 1 && helpers > 0)
        .then(|| std::sync::Arc::new(ahead::Ahead::new(&missing, helpers)));
    cache.make_ahead(ahead.clone());
    let threaded = std::thread::scope(|scope| {
        // Whichever way this ends, the helpers begin nothing more.
        let _stop = ahead.as_deref().map(|ahead| {
            for _ in 0..helpers {
                let missing = &missing;
                let help = move || {
                    ahead.help(missing, |l| layer_audio(l, frames, beat, project.seed));
                };
                // With fewer helpers, or none, the fetch thread makes the rest.
                let _ = std::thread::Builder::new().spawn_scoped(scope, help);
            }
            ahead::Stop(ahead)
        });
        // A rendezvous: the fetcher holds at most one layer the sum hasn't taken.
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let cache = &mut *cache;
        let fetcher = std::thread::Builder::new().spawn_scoped(scope, move || {
            for layer in layers() {
                let audio = fetch(cache, layer);
                let failed = audio.is_err();
                // A closed channel means the sum stopped on an error.
                if tx.send((layer, audio)).is_err() || failed {
                    break;
                }
            }
        });
        if fetcher.is_err() {
            return Ok(false);
        }
        for (layer, audio) in rx {
            add(layer, audio?)?;
        }
        Ok::<_, io::Error>(true)
    });
    cache.make_ahead(None);
    if !threaded? {
        for layer in layers() {
            add(layer, fetch(cache, layer)?)?;
        }
    }
    Ok(())
}

/// The frames at which the notes and clips of these layers start, in order, each
/// with the place of its layer, for those that are `heard`.
fn strikes(keys: &[&Layer], beat: f64, heard: impl Fn(&Layer) -> bool) -> Vec<(usize, u8)> {
    let mut at: Vec<(usize, u8)> = (0..)
        .zip(keys)
        .filter(|(_, key)| heard(key))
        .flat_map(|(place, key)| {
            let notes = key.notes.iter().map(|n| (n.beat * beat).round() as usize);
            let clips = key.clips.iter().map(|c| c.bounds(beat).0);
            notes.chain(clips).map(move |at| (at, place))
        })
        .collect();
    at.sort_unstable();
    at
}

/// As `Gate`, held down for `length_ms` from each strike however long it sounds.
/// The strikes are known, so the way down starts early and is there in time, and
/// three equal stages leave it no corner: a corner ticks on a low tone.
#[derive(Clone)]
struct Hold {
    attack: f64,
    release: f64,
    floor: f64,
    /// How far ahead of a strike the way down starts.
    early: usize,
    length: usize,
    next: usize,
    /// Where the last strike's hold ends in the score.
    until: Option<usize>,
    stages: [f64; 3],
}

impl Hold {
    /// Before the first frame, already on the way to a strike at the start.
    fn new(strikes: &[(usize, u8)], open: impl Fn(u8) -> bool, ms: f64, d: &Duck) -> Self {
        let mut hold = Self {
            attack: 0.,
            release: 0.,
            floor: 1.,
            early: 0,
            length: 0,
            next: 0,
            until: None,
            stages: [1.; 3],
        };
        hold.follow(ms, d);
        // Counted from `early` frames before the score.
        (0..hold.early).for_each(|ahead| _ = hold.step(strikes, &open, ahead));
        hold
    }

    /// Other numbers from here on; a strike that has begun keeps its length.
    fn follow(&mut self, ms: f64, d: &Duck) {
        const EARLIEST_MS: f64 = 20.;
        let coefficient = |ms: f64| 1. - (-3. / (48. * ms)).exp();
        self.attack = coefficient(d.attack_ms);
        self.release = coefficient(d.release_ms);
        self.floor = 10f64.powf(-d.drop_db / 20.);
        // Twice the attack is nearly all of the way down.
        self.early = ((2. * d.attack_ms).min(EARLIEST_MS) * 48.).round() as usize;
        self.length = (ms * 48.).round() as usize;
    }

    /// The gain in this frame. `open` says which layers trigger it.
    fn tick(&mut self, strikes: &[(usize, u8)], open: impl Fn(u8) -> bool, now: usize) -> f32 {
        self.step(strikes, open, now + self.early)
    }

    /// The same for a strike that is due in frame `i`.
    fn step(&mut self, strikes: &[(usize, u8)], open: impl Fn(u8) -> bool, i: usize) -> f32 {
        while let Some(&(at, key)) = strikes.get(self.next).filter(|s| s.0 <= i) {
            if open(key) {
                self.until = Some(at + self.length);
            }
            self.next += 1;
        }
        // An `early` that a hand changes does not move the end.
        let held = self.until.is_some_and(|end| i < end + self.early);
        let (mut toward, rate) = if held {
            (self.floor, self.attack)
        } else {
            (1., self.release)
        };
        for stage in &mut self.stages {
            *stage += rate * (toward - *stage);
            toward = *stage;
        }
        toward as f32
    }
}

/// Holds a layer down for as long as its trigger sounds.
#[derive(Clone)]
struct Gate {
    attack: f64,
    release: f64,
    floor: f64,
    gain: f64,
    hold: usize,
}

impl Gate {
    fn new(d: &Duck) -> Self {
        let mut gate = Self {
            attack: 0.,
            release: 0.,
            floor: 1.,
            gain: 1.,
            hold: 0,
        };
        gate.follow(d);
        gate
    }

    fn follow(&mut self, d: &Duck) {
        let coefficient = |ms: f64| 1. - (-1. / (48. * ms)).exp();
        self.attack = coefficient(d.attack_ms);
        self.release = coefficient(d.release_ms);
        self.floor = 10f64.powf(-d.drop_db / 20.);
    }

    /// `key` is how loud the trigger is in this frame.
    fn tick(&mut self, key: f32) -> f32 {
        // Hold across zero crossings for 10 ms. Fixed -30 dBFS gate.
        if key >= 0.031622775 {
            self.hold = 480;
        }
        if self.hold > 0 {
            self.gain += self.attack * (self.floor - self.gain);
            self.hold -= 1;
        } else {
            self.gain += self.release * (1. - self.gain);
        }
        self.gain as f32
    }
}

fn duck_for(bed: &mut [Stereo], strikes: &[(usize, u8)], ms: f64, d: &Duck) {
    let mut hold = Hold::new(strikes, |_| true, ms, d);
    for (i, frame) in bed.iter_mut().enumerate() {
        let gain = hold.tick(strikes, |_| true, i);
        *frame = frame.map(|x| x * gain);
    }
}

fn duck(bed: &mut [Stereo], side: &[Stereo], d: &Duck) {
    let mut gate = Gate::new(d);
    for (frame, key) in bed.iter_mut().zip(side) {
        let gain = gate.tick(key[0].abs().max(key[1].abs()));
        *frame = frame.map(|x| x * gain);
    }
}

#[test]
fn duck_reaches_requested_level_and_recovers() {
    let mut bed = vec![[0.25; 2]; RATE];
    let mut key = vec![[0.; 2]; RATE];
    key[..RATE / 2].fill([0.1; 2]);
    duck(
        &mut bed,
        &key,
        &Duck {
            layer: "voice".into(),
            drop_db: 12.,
            attack_ms: 5.,
            release_ms: 20.,
            also: vec![],
            length_ms: None,
        },
    );
    let db = |i: usize| 20. * (bed[i][0] / 0.25).log10();
    assert!((db(RATE / 3) + 12.).abs() < 0.001);
    assert!(db(RATE - 1).abs() < 0.001);
}

/// The words a print holds over a frame range, for some of its layers.
pub(crate) struct Excerpt {
    /// Signed 24-bit words, frame by frame.
    words: Vec<[i32; 2]>,
    /// The whole score's common trim, as in the print's meters.
    common_trim_db: f32,
    /// The print's `tail_risk`: some layer was still above −80 dBFS in its
    /// last two seconds, so the fixed 4 s tail may cut an echo short.
    tail_risk: bool,
    /// When asked for: each selected layer's peak word over these frames
    /// (after the common trim), by layer id.
    layer_peaks: Option<BTreeMap<String, f32>>,
}

impl Excerpt {
    /// BS.1770 integrated loudness and sample peak of these words.
    pub(crate) fn loudness(&self) -> crate::loudness::Reading {
        crate::loudness::measure_words(&self.words)
    }

    /// Each selected layer's sample peak over the excerpt in dBFS (null when
    /// silent there), in score order; `None` when not asked for.
    pub(crate) fn layer_peaks_dbfs(&self, project: &Project) -> Option<serde_json::Value> {
        let peaks = self.layer_peaks.as_ref()?;
        Some(
            project
                .layers
                .iter()
                .filter_map(|l| {
                    let p = peaks.get(&l.id)?;
                    Some((
                        l.id.clone(),
                        serde_json::json!(crate::loudness::peak_dbfs(*p as u32)),
                    ))
                })
                .collect::<serde_json::Map<_, _>>()
                .into(),
        )
    }

    /// The selected layers with the highest peaks over the excerpt, loudest
    /// first, at most `n` (empty when not asked for).
    pub(crate) fn loudest(&self, n: usize) -> Vec<(String, f64)> {
        self.layer_peaks.as_ref().map_or(vec![], |p| loudest(p, n))
    }
}

/// Exactly what a print of `project` holds over `frames` for the layers marked
/// in `selection` (aligned with `project.layers`): those frames of `mix.wav`
/// when every layer is selected, else the integer sum of the selected stems'
/// words. Every layer counts toward the common trim, selected or not, so an
/// excerpt is always comparable with the print. A changed layer is synthesized
/// in full: synthesizing only up to the range would leave the trim unknown.
///
/// A subset of stems can sum higher than the mix where the layers left out
/// were cancelling. Such a selection is refused rather than clipped or wrapped.
///
/// With `layer_peaks`, also each selected layer's peak over `frames`: free
/// for a partial selection (read while summing), one more read of the range
/// per layer when every layer is selected (only `deliver` and `fit` ask).
pub(crate) fn print_range(
    project: &Project,
    cache: &mut Stems,
    selection: &[bool],
    frames: std::ops::Range<usize>,
    layer_peaks: bool,
) -> Result<Excerpt, String> {
    assert_eq!(selection.len(), project.layers.len());
    let all = selection.iter().all(|&s| s);
    // Integer words in f64, exact as in the mix, so no pass can overflow.
    let mut sum = vec![[0f64; 2]; if all { 0 } else { frames.len() }];
    let mut peaks = BTreeMap::new();
    let mut current = 0;
    let print = print_words(project, cache, |layer, words, pass| {
        // A retry with the common trim hands every stem again.
        if pass != current {
            sum.fill([0.; 2]);
            peaks.clear();
            current = pass;
        }
        let index = project.layers.iter().position(|l| l.id == layer.id);
        if !index.is_some_and(|i| selection[i]) {
            return Ok(());
        }
        if all {
            if layer_peaks {
                let top = words[frames.clone()]
                    .iter()
                    .flatten()
                    .fold(0f32, |m, x| m.max(x.abs()));
                peaks.insert(layer.id.clone(), top);
            }
            return Ok(());
        }
        let mut top = 0f32;
        for (total, word) in sum.iter_mut().zip(&words[frames.clone()]) {
            total[0] += f64::from(word[0]);
            total[1] += f64::from(word[1]);
            top = top.max(word[0].abs()).max(word[1].abs());
        }
        peaks.insert(layer.id.clone(), top);
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    let sum = if all {
        &print.mix[frames.clone()]
    } else {
        &sum
    };
    Ok(Excerpt {
        words: full_scale(sum).map_err(|(frame, word)| {
            format!(
                "the selected layers sum to {:+.2} dBFS at frame {}, beyond 24-bit full scale; \
                 the layers left out cancel them there in the print. Refusing rather than \
                 clipping: select other layers",
                20. * (word.abs() / f64::from(PCM)).log10(),
                frames.start + frame
            )
        })?,
        common_trim_db: print.report.common_trim_db,
        tail_risk: print.report.tail_risk,
        layer_peaks: (layer_peaks || !all).then_some(peaks),
    })
}

/// Signed 24-bit words, or the first frame (and its value) that doesn't fit.
fn full_scale(sum: &[[f64; 2]]) -> Result<Vec<[i32; 2]>, (usize, f64)> {
    let mut words = Vec::with_capacity(sum.len());
    for (frame, pair) in sum.iter().enumerate() {
        if let Some(&x) = pair.iter().find(|x| !(MIN_WORD..=MAX_WORD).contains(*x)) {
            return Err((frame, x));
        }
        words.push(pair.map(|x| x as i32));
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Point, testing::ensemble};

    /// The reported common trim for every `f32` gain, against `f32::log10`
    /// (`20. * gain.log10()`, what other targets compute). Exhaustive, so a
    /// few minutes in release; run it on the build machine whenever its glibc
    /// or compiler changes: `cargo test --release --locked --lib trim_db --
    /// --ignored`. On a glibc older than 2.43 `f32::log10` calls an older
    /// `log10f`, which may round differently: the test then reports that.
    #[test]
    #[ignore = "exhaustive: 2^32 inputs"]
    fn trim_db_is_unchanged_for_every_f32() {
        let mut differ = 0u64;
        let mut first = None;
        for bits in 0..=u32::MAX {
            let gain = std::hint::black_box(f32::from_bits(bits));
            let (new, old) = (trim_db(gain), 20. * gain.log10());
            if new.to_bits() != old.to_bits() && !(new.is_nan() && old.is_nan()) {
                differ += 1;
                first.get_or_insert((bits, new, old));
            }
        }
        assert_eq!(
            differ, 0,
            "first difference (gain bits, new, old): {first:?}"
        );
    }

    /// The facts about `trim_db` that hold with any C library: no trim is
    /// 0 dB, the one double-rounding input gives the correctly rounded value,
    /// and across the range a trim can take the figure is within a rounding
    /// step of the exact 64-bit value.
    #[test]
    fn trim_db_is_the_rounded_log_of_the_gain() {
        assert_eq!(trim_db(1.).to_bits(), 0f32.to_bits());
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        assert_eq!(
            trim_db(f32::from_bits(0x0EFE_EE7A)).to_bits(),
            (20. * f32::from_bits(0xC1E9_9D23)).to_bits()
        );
        assert!(trim_db(0.).is_infinite() && trim_db(0.) < 0.);
        let mut gain = 1f32;
        while gain > 1e-6 {
            let exact = 20. * f64::from(gain).log10();
            let got = f64::from(trim_db(gain));
            assert!(
                (got - exact).abs() <= exact.abs() * 1e-6 + 1e-6,
                "gain {gain:e}: {got} against {exact}"
            );
            gain *= 0.937;
        }
    }

    #[test]
    fn analog_controls_change_the_signal_on_each_voice() {
        use crate::model::{Note, Synth, Target, Wave};
        let mut layer = ensemble().layers.remove(0);
        for voice in ["round", "poly", "velvet"] {
            layer.voice = voice.into();
            let patch = Synth::for_voice(voice).unwrap();
            let note = Note {
                beat: 0.,
                len: 0.5,
                key: if voice == "round" { 36 } else { 62 },
                vel: 104,
            };
            let play = |patch, cc, tone| {
                let mut l = layer.clone();
                l.tone = tone;
                l.synth = Some(patch);
                let mut out = vec![[0.; 2]; 24000];
                voices::sound(&mut out, &vec![cc; 24000], &l, &note, 10000, 1, 30000);
                assert!(out.iter().flatten().all(|x| x.is_finite()));
                assert_eq!(out[0], [0., 0.]);
                out
            };
            let reference = play(patch, 0.5, 0.5);
            assert_eq!(reference.iter().all(|s| s[0] == s[1]), voice == "round");
            assert_eq!(reference, play(patch, 0.5, 0.5));
            assert_ne!(reference, play(patch, 0.1, 0.5));
            assert_ne!(reference, play(patch, 0.5, 0.1));
            if voice == "velvet" {
                for changed in [
                    Synth {
                        thickness: Some(0.),
                        ..patch
                    },
                    Synth {
                        pwm: Some(0.),
                        ..patch
                    },
                ] {
                    assert_ne!(reference, play(changed, 0.5, 0.5));
                }
            }
            for tweak in [
                |s: &mut Synth| s.lfo_hz = 12.,
                |s: &mut Synth| s.lfo_depth = 1.,
                |s: &mut Synth| s.lfo_target = Target::Pitch,
                |s: &mut Synth| s.lfo_wave = Wave::Triangle,
                |s: &mut Synth| s.detune_cents = 30.,
                |s: &mut Synth| s.drive = 0.,
                |s: &mut Synth| s.attack_ms = 100.,
                |s: &mut Synth| s.release_ms = 10.,
            ] {
                let mut changed = patch;
                tweak(&mut changed);
                let signal = play(changed, 0.5, 0.5);
                let delta = signal
                    .iter()
                    .zip(&reference)
                    .map(|(x, y)| (x[0] - y[0]).abs())
                    .fold(0., f32::max);
                assert!(delta > 0.0001, "{voice} {changed:?}");
            }
            let mut off = patch;
            off.lfo_depth = 0.;
            let flat = play(off, 0.5, 0.5);
            off.lfo_wave = Wave::Triangle;
            off.lfo_hz = 11.;
            assert_eq!(flat, play(off, 0.5, 0.5));
        }
    }

    #[test]
    fn kit_controls_are_independent_and_noise_can_be_disabled() {
        use crate::model::Drum;
        for mut layer in crate::testing::score("analog").layers {
            let Some(mut patch) = layer.drum else {
                continue;
            };
            let note = layer.notes[0];
            let mut play = |patch, seed| {
                layer.drum = Some(patch);
                let mut out = vec![[0.; 2]; 19200];
                voices::sound(&mut out, &[0.5; 19200], &layer, &note, 19200, seed, 0);
                assert!(out.iter().flatten().all(|x| x.is_finite()));
                assert_eq!(out[0], [0., 0.]);
                assert_eq!(out.last(), Some(&[0., 0.]));
                out
            };
            patch.noise = 0.;
            let clean = play(patch, 1);
            assert!(clean.iter().any(|x| x[0].abs() > 0.01));
            assert_eq!(clean, play(patch, 2));
            for changed in [
                Drum {
                    strike: 0.,
                    ..patch
                },
                Drum { body: 0., ..patch },
                Drum {
                    decay_ms: 20.,
                    ..patch
                },
                Drum {
                    damping: 1.,
                    ..patch
                },
                Drum {
                    tune_semitones: 12.,
                    ..patch
                },
            ] {
                assert_ne!(clean, play(changed, 1));
            }
            assert!(
                play(
                    Drum {
                        body: 0.,
                        strike: 0.,
                        ..patch
                    },
                    1
                )
                .iter()
                .all(|x| *x == [0.; 2])
            );
            patch.noise = 0.5;
            let wire = play(patch, 3);
            assert_ne!(clean, wire);
            assert_eq!(wire, play(patch, 3));
            assert_ne!(wire, play(patch, 4));
        }
    }

    /// A one-layer score for `voice` with sparse notes, on the plain path or
    /// (with `perform`) the performance path.
    fn onset_layer(voice: &str, perform: bool, beats: &[f64]) -> Layer {
        use crate::model::{Drum, Note, Synth};
        let mut layer = ensemble().layers.remove(0);
        layer.voice = voice.into();
        layer.synth = Synth::for_voice(voice);
        layer.drum = Drum::for_voice(voice);
        layer.automation.clear();
        layer.gain = 1.;
        layer.pan = 0.3;
        layer.space = 0.4;
        layer.performance = perform.then(|| crate::control::Performance {
            stable: true,
            ..Default::default()
        });
        layer.notes = beats
            .iter()
            .map(|&beat| Note {
                beat,
                len: 0.25,
                key: if voice == "bass" { 40 } else { 62 },
                vel: 90,
            })
            .collect();
        layer
    }

    // Independent oracle for the earlier one-note route: directly invoke
    // the existing gated voices and inserts, without the new source or bus.
    #[test]
    fn continuous_absent_matches_gated_path_bit_for_bit() {
        let beat = 24000.;
        let frames = RATE;
        for voice in crate::model::VOICES
            .into_iter()
            .filter(|v| !matches!(*v, "audio" | "group"))
        {
            for perform in [false, true] {
                let l = onset_layer(voice, perform, &[0.]);
                let seed = layer_seed(&l, 17);
                let mut reference = vec![[0.; 2]; frames];
                let cc = vec![0.5; frames];
                if perform {
                    voices::perform(&mut reference, &cc, &l, beat, seed);
                } else {
                    let n = &l.notes[0];
                    voices::sound(&mut reference, &cc, &l, n, 6000, seed ^ u64::from(n.key), 0);
                }
                if voice == "poly" {
                    voices::chorus(&mut reference, l.space as f32);
                }
                effects::finish(&mut reference, &l, beat);
                let (actual, _) = layer_audio(&l, frames, beat, 17);
                let bits = |x: &f32| x.to_bits();
                assert!(
                    reference
                        .iter()
                        .flatten()
                        .map(bits)
                        .eq(actual.iter().flatten().map(bits)),
                    "{voice} performance={perform}"
                );
            }
        }
    }

    /// The first frame of the stem that is not exactly zero.
    fn first_sound(audio: &[Stereo]) -> Option<usize> {
        audio.iter().position(|s| *s != [0.; 2])
    }

    #[test]
    fn every_instrument_starts_one_frame_after_its_cue_on_both_paths() {
        // `cues` reports `round(beat × frames per beat)`; every voice's
        // envelope is exactly zero there, so the first sample that is not
        // zero is the next frame. Awkward tempos keep the cue off a whole beat.
        // Clips have no note envelope: their first word is on the cue itself.
        for voice in crate::model::VOICES
            .into_iter()
            .filter(|v| !matches!(*v, "audio" | "group"))
        {
            for perform in [false, true] {
                for bpm in [113.7, 77.77, 241.3] {
                    let beat = 60. * RATE as f64 / bpm;
                    let at = 1.3721;
                    let cue = crate::timing::frame(at, beat);
                    let frames = cue + RATE;
                    let layer = onset_layer(voice, perform, &[at]);
                    let (audio, _) = layer_audio(&layer, frames, beat, 7);
                    let label = format!("{voice} perform={perform} {bpm}");
                    assert_eq!(first_sound(&audio), Some(cue + 1), "{label}");
                    // A note moved by one frame's worth of beats starts one
                    // frame later.
                    let moved = at + 1. / beat;
                    assert_eq!(crate::timing::frame(moved, beat), cue + 1, "{label}");
                    let layer = onset_layer(voice, perform, &[moved]);
                    let (later, _) = layer_audio(&layer, frames, beat, 7);
                    assert_eq!(first_sound(&later), Some(cue + 2), "{label}");
                    // With stable variation the whole stem moves by exactly one
                    // frame, except where a voice reads absolute time.
                    if perform {
                        // Up to the stem's own end fade, which is fixed in time.
                        let end = frames - RATE / 4 - 1;
                        let shifted = later[1..end] == audio[..end - 1];
                        assert_eq!(
                            shifted,
                            !ABSOLUTE_TIME.contains(&voice),
                            "{label}: whole-stem shift"
                        );
                    }
                }
            }
        }
    }

    /// Voices whose sound depends on the absolute frame, not only on the
    /// time since the note started: the analog voices' LFO runs on the score
    /// clock.
    const ABSOLUTE_TIME: [&str; 3] = ["poly", "round", "velvet"];

    #[test]
    fn a_note_after_silence_starts_one_frame_after_its_cue() {
        // Two notes far apart: the second starts in digital silence.
        for voice in crate::model::VOICES
            .into_iter()
            .filter(|v| !matches!(*v, "audio" | "group"))
        {
            for perform in [false, true] {
                let bpm = 97.3;
                let beat = 60. * RATE as f64 / bpm;
                let mut layer = onset_layer(voice, perform, &[0.25, 11.6187]);
                // A room never decays to exact zero; this note must.
                layer.space = 0.;
                let second = crate::timing::frame(11.6187, beat);
                let (mut audio, _) = layer_audio(&layer, second + RATE, beat, 3);
                assert!(
                    audio[second] == [0.; 2],
                    "{voice}: not silent before the cue"
                );
                audio.drain(..second);
                assert_eq!(first_sound(&audio), Some(1), "{voice} perform={perform}");
            }
        }
    }

    #[test]
    fn wav_words_outside_24_bits_are_refused_not_wrapped() {
        let mut ok = vec![];
        write_wav(&mut ok, &[[8_388_607i32, -8_388_608]]).unwrap();
        assert_eq!(ok[44..], [0xff, 0xff, 0x7f, 0x00, 0x00, 0x80]);
        for bad in [[8_388_608i32, 0], [0, -8_388_609], [i32::MAX, 0]] {
            let mut out = vec![];
            let err = write_wav(&mut out, &[[0, 0], bad]).unwrap_err();
            assert!(err.to_string().contains("at frame 1"), "{err}");
        }
        for bad in [[0.5f64, 0.], [f64::NAN, 0.], [8_388_607.5, 0.]] {
            assert!(write_wav(&mut vec![], &[bad]).is_err(), "{bad:?}");
        }
        assert!(write_wav(&mut vec![], &[[-8_388_608f32, 8_388_607.]]).is_ok());
    }

    #[test]
    fn full_scale_is_the_signed_24_bit_range() {
        let top = f64::from((1 << 23) - 1);
        let bottom = -f64::from(1 << 23);
        assert_eq!(
            full_scale(&[[top, bottom], [0., -0.], [-1., 1.]]),
            Ok(vec![[8_388_607, -8_388_608], [0, 0], [-1, 1]])
        );
        assert_eq!(full_scale(&[[0.; 2], [0., top + 1.]]), Err((1, top + 1.)));
        assert_eq!(full_scale(&[[bottom - 1., 0.]]), Err((0, bottom - 1.)));
        assert_eq!(full_scale(&[]), Ok(vec![]));
    }

    #[test]
    fn tempo_map_controls_interpolate_between_mapped_frames() {
        let mut p = ensemble();
        p.tempo_map =
            serde_json::from_str(r#"[{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]"#)
                .unwrap();
        let layer = &mut p.layers[0];
        layer.automation = vec![
            Point {
                beat: 0.,
                value: 0.,
            },
            Point {
                beat: 5.,
                value: 1.,
            },
        ];
        layer.lanes = serde_json::from_str(
            r#"[{"param":"gain","points":[{"beat":0,"value":0},{"beat":5,"value":1}]}]"#,
        )
        .unwrap();
        layer.gestures = serde_json::from_str(
            r#"[{"id":"move","links":[{"param":"pan","from":0,"to":1}],
                 "points":[{"beat":0,"value":0},{"beat":5,"value":1}]}]"#,
        )
        .unwrap();
        p.validate().unwrap();
        let score = p.scheduled();
        let layer = &score.layers[0];
        let cc = automation(layer, 80_000, 24_000.);
        assert_eq!(cc[39_271], 0.5);
        assert_eq!(cc[78_542], 1.);
        let mut cursor = Cursor::new(layer, 24_000.);
        for _ in 0..=39_271 {
            cursor.advance();
        }
        // Native controls average the most recent 192 samples.
        let expected = (39_271. - 95.5) / 78_542.;
        for param in [Param::Gain, Param::Pan] {
            assert!((cursor.get(param).unwrap() - expected).abs() < 1e-6);
        }
        assert_eq!(p.layers[0].automation[1].beat, 5.);
        p.layers[0].lanes[0].points[0].beat = 4.99997;
        assert!(p.validate().unwrap_err().contains("distinct frames"));
    }

    #[test]
    fn modulation_interpolates_and_holds_endpoints() {
        let mut l = ensemble().layers.remove(0);
        l.automation.clear();
        assert_eq!(automation(&l, 4, 2.), [0.5; 4]);
        l.automation = vec![
            Point {
                beat: 1.,
                value: 0.,
            },
            Point {
                beat: 3.,
                value: 1.,
            },
        ];
        assert_eq!(automation(&l, 8, 2.), [0., 0., 0., 0.25, 0.5, 0.75, 1., 1.]);
    }

    #[test]
    fn non_finite_samples_cannot_be_cast_to_silent_pcm() {
        let mut p = ensemble();
        p.layers.truncate(1);
        p.layers[0].notes.truncate(1);
        p.layers[0].notes[0].beat = 0.;
        p.layers[0].automation.clear();
        p.beats = 1.;
        p.layers[0].gain = f64::NAN; // fault injected downstream of validation
        let dir = tempfile::tempdir().unwrap();
        let err = render_wavs(&p, dir.path(), &mut Stems::off())
            .err()
            .unwrap();
        assert!(err.to_string().contains("non-finite sample"));
        assert!(!dir.path().join("mix.wav").exists());
    }

    #[test]
    fn all_voices_respond_to_tone_and_modulation() {
        for mut layer in ensemble().layers {
            let note = layer.notes[0];
            let synth = |layer: &Layer, m| {
                let mut audio = vec![[0.; 2]; 8192];
                voices::sound(&mut audio, &[m; 8192], layer, &note, 7200, 1, 0);
                assert_eq!(audio[0], [0.; 2]);
                assert!(audio.iter().flatten().all(|x| x.is_finite()));
                audio
            };
            layer.tone = 0.;
            let dark = synth(&layer, 0.);
            let modulated = synth(&layer, 1.);
            layer.tone = 1.;
            let bright = synth(&layer, 0.);
            for version in [modulated, bright] {
                let delta = dark
                    .iter()
                    .zip(version)
                    .map(|(x, y)| (x[0] - y[0]).abs())
                    .fold(0f32, f32::max);
                assert!(delta > 0.0001, "{}: {delta}", layer.id);
            }
        }
    }

    #[test]
    fn stem_gain_scales_the_whole_tail() {
        let mut part = ensemble()
            .layers
            .into_iter()
            .find(|l| l.id == "pluck")
            .unwrap();
        part.notes.truncate(1);
        part.automation.clear();
        part.pan = -1.;
        part.gain = 1.;
        let synth = |l: &Layer| layer_audio(l, RATE, 24000., 123).0;
        let unity = synth(&part);
        part.gain = 0.5;
        let half = synth(&part);
        assert!(unity[44000..].iter().any(|x| x[0].abs() > 0.00001));
        assert_eq!(unity.last().unwrap(), &[0.; 2]);
        for (full, quiet) in unity.iter().zip(half) {
            assert_eq!(quiet, [full[0] * 0.5, 0.]);
        }
        part.space = 0.;
        let no_fx = synth(&part);
        assert!(no_fx[44000..].iter().all(|x| x[0].abs() < 0.00001));
    }
}
