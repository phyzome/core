use super::{Layer, RATE, Stereo};
use crate::control::{Cursor, Param, Param::*};

mod inserts;
mod returns;
pub(super) use returns::sweep;

#[derive(Clone)]
struct Line {
    data: Vec<f32>,
    cursor: usize,
    damper: f32,
}

impl Line {
    fn new(length: usize) -> Self {
        Self {
            data: vec![0.; length],
            cursor: 0,
            damper: 0.,
        }
    }

    fn tap(&self) -> f32 {
        self.data[self.cursor]
    }

    fn push(&mut self, input: f32) {
        filter(&mut self.damper, input, 0.47);
        self.store(self.damper);
    }

    fn store(&mut self, value: f32) {
        self.data[self.cursor] = value;
        self.cursor += 1;
        if self.cursor == self.data.len() {
            self.cursor = 0;
        }
    }
}

// Long rests shouldn't leave recursive filters calculating subnormals.
fn filter(state: &mut f32, input: f32, coefficient: f32) {
    *state += coefficient * (input - *state);
    if state.abs() < 1e-20 {
        *state = 0.;
    }
}

/// The level, from 0 to 1 over 10 ms, of what is opened under a sounding note.
pub(super) fn open_gently(open: &mut f32) -> f32 {
    *open = (*open + 1. / 480.).min(1.);
    *open * *open * (3. - 2. * *open)
}

#[derive(Clone)]
struct Space {
    echo: [Line; 2],
    room: [Line; 8],
    low: f32,
    open: f32,
}

impl Space {
    fn new(beat: f64) -> Self {
        Self {
            echo: [
                Line::new((beat * 0.75).round() as usize),
                Line::new(beat.round() as usize),
            ],
            room: [1301, 1553, 1759, 1987, 2203, 2557, 2917, 3301].map(Line::new),
            low: 0.,
            open: 1.,
        }
    }

    fn wet(&mut self, mono: f32, amount: f32) -> Stereo {
        // Opened in the middle of a note, it takes the sound in over 10 ms, or
        // the first echo would begin with an edge.
        let mono = if self.open < 1. {
            mono * open_gently(&mut self.open)
        } else {
            mono
        };
        filter(&mut self.low, mono, 0.02);
        let send = mono - self.low; // no deep bass into the echoes
        let a = self.echo[0].tap();
        let b = self.echo[1].tap();
        self.echo[0].push(send + b * 0.36);
        self.echo[1].push(send + a * 0.36);

        // Householder reflection (I - 2uuᵀ) conserves energy before damping.
        let taps: [f32; 8] = std::array::from_fn(|i| self.room[i].tap());
        let common = 0.25 * taps.iter().sum::<f32>();
        let feed = 0.33 * (send + 0.3 * (a + b));
        for (i, line) in self.room.iter_mut().enumerate() {
            let injection = if i % 2 == 0 { feed } else { -feed };
            line.push(injection + (0.67 + 0.15 * amount) * (taps[i] - common));
        }
        let [p, q, r, s, t, u, v, w] = taps;
        [
            0.30 * a + 0.32 * (p - q + r + s),
            0.25 * b + 0.32 * (t + u + v - w),
        ]
    }
}

// Mid stays intact; subtract a one-pole low-pass from the side only.
// At width=1 and cutoff=0, bypass the matrix (including its rounding).
fn image(input: Stereo, width: f32, coefficient: f32, low: &mut f32) -> Stereo {
    if width == 1. && coefficient == 0. {
        return input;
    }
    let mid = 0.5 * (input[0] + input[1]);
    let mut side = 0.5 * (input[0] - input[1]);
    if coefficient > 0. {
        filter(low, side, coefficient);
        side -= *low;
    }
    [mid + width * side, mid - width * side]
}

fn mono_below(hz: f64) -> f32 {
    1. - (-std::f32::consts::TAU * hz as f32 / RATE as f32).exp()
}

#[derive(Clone, Default, serde::Serialize)]
pub(super) struct Meters {
    pub(super) last_2s_peak: f32,
    fade_window_peak: f32,
    max_wet_reduction_db: f32,
}

impl Meters {
    /// Exact bit patterns, for the stem cache.
    pub(super) fn to_bits(&self) -> [u32; 3] {
        [
            self.last_2s_peak.to_bits(),
            self.fade_window_peak.to_bits(),
            self.max_wet_reduction_db.to_bits(),
        ]
    }

    pub(super) fn from_bits([a, b, c]: [u32; 3]) -> Self {
        Self {
            last_2s_peak: f32::from_bits(a),
            fade_window_peak: f32::from_bits(b),
            max_wet_reduction_db: f32::from_bits(c),
        }
    }
}

pub(super) fn pan_gains(pan: f64) -> Stereo {
    let angle = (1. + pan) * std::f64::consts::FRAC_PI_4;
    [angle.cos() as f32, angle.sin() as f32]
}

pub(super) fn finish(audio: &mut [Stereo], layer: &Layer, beat: f64) -> Meters {
    let mut controls = Cursor::new(layer, beat).follow_only(Cursor::effect);
    let mut finish = Finish::new(layer, beat, &controls, audio.len());
    for (i, frame) in audio.iter_mut().enumerate() {
        controls.advance();
        finish.tick(frame, i, layer, &controls);
    }
    if let Some(comp) = finish.comp {
        finish.meters.max_wet_reduction_db = comp.max_reduction_db;
    }
    if let Some(settings) = &layer.voice_processing {
        super::processing::process(audio, settings.de_ess_db, settings.ceiling_dbtp);
        let peak = |frames| {
            audio
                .iter()
                .rev()
                .take(frames)
                .flatten()
                .fold(0_f32, |p, x| p.max(x.abs()))
        };
        finish.meters.last_2s_peak = peak(2 * RATE);
        finish.meters.fade_window_peak = peak(RATE / 4);
    }
    finish.meters
}

#[derive(Clone)]
pub(super) struct Finish {
    len: usize,
    /// Recordings and groups pass at unity in the centre, with no DC blocker.
    plain: bool,
    /// Only recordings and groups that nothing rings on in end without the tail
    /// fade.
    fades: bool,
    /// The print goes on after the score, so that only what rings is faded.
    tail: bool,
    sends: returns::Sends,
    pass: Option<inserts::Pass>,
    eq: Option<inserts::Bell>,
    vowel: Option<inserts::Vowel>,
    comp: Option<inserts::Compressor>,
    crush: Option<inserts::Crush>,
    space: Option<Space>,
    spare: Option<Space>,
    static_pan: Stereo,
    dc: Stereo,
    low: f32,
    coefficient: f32,
    meters: Meters,
}

impl Finish {
    pub(super) fn new(layer: &Layer, beat: f64, controls: &Cursor, len: usize) -> Self {
        let plain = matches!(layer.voice.as_str(), "audio" | "group");
        Self {
            len,
            plain,
            fades: !(plain && super::dry(layer)),
            tail: true,
            sends: returns::Sends::new(controls).at_tempo(beat),
            pass: [HighPassHz, LowPassHz]
                .into_iter()
                .any(|p| controls.get(p).is_some())
                .then(inserts::Pass::default),
            eq: controls.active(EqDb).then(inserts::Bell::default),
            vowel: controls.active(VowelMix).then(inserts::Vowel::default),
            comp: controls.active(CompMix).then(inserts::Compressor::default),
            crush: controls.active(Crush).then(inserts::Crush::default),
            space: (layer.space != 0.).then(|| Space::new(beat)),
            spare: None,
            static_pan: pan_gains(layer.pan),
            dc: [0.; 2],
            low: 0.,
            coefficient: mono_below(layer.bass_mono_hz),
            meters: Meters::default(),
        }
    }

    /// Has echoes and a room ready for a layer without `space`, so that it can
    /// be raised while the layer plays. They cost nothing until then. A print of
    /// nothing but dry recordings has no `tail`: there a hand's effect must not
    /// fade the recording itself.
    pub(super) fn spare_space(&mut self, beat: f64, tail: bool) {
        self.tail = tail;
        self.spare = self.space.is_none().then(|| Space::new(beat));
    }

    /// Puts them to use, gently when the layer is `sounding` already. Allocates
    /// nothing.
    pub(super) fn open_space(&mut self, sounding: bool) {
        self.fades |= self.plain && self.tail;
        if self.space.is_none() {
            self.space = self.spare.take().map(|s| Space {
                open: if sounding { 0. } else { 1. },
                ..s
            });
        }
    }

    /// Puts in what a control needs that a hand has just taken, if the layer went
    /// without. Echo, room and chorus need lines, so those must be there already.
    /// Allocates nothing.
    pub(super) fn wake(&mut self, param: Param, sounding: bool) {
        // A score keeps it as a lane, and a layer with one is not `dry`.
        self.fades |= self.plain && self.tail && param.fixed().is_some();
        match param {
            HighPassHz | LowPassHz if self.pass.is_none() => {
                self.pass = Some(if sounding {
                    inserts::Pass::late()
                } else {
                    inserts::Pass::default()
                });
            }
            EqDb => _ = self.eq.get_or_insert_default(),
            VowelMix => _ = self.vowel.get_or_insert_default(),
            CompMix => _ = self.comp.get_or_insert_default(),
            Crush => _ = self.crush.get_or_insert_default(),
            _ => (),
        }
    }

    pub(super) fn set_bass_mono(&mut self, hz: f64) {
        self.coefficient = mono_below(hz);
    }

    pub(super) fn tick(&mut self, frame: &mut Stereo, i: usize, layer: &Layer, controls: &Cursor) {
        let len = self.len;
        let amount = layer.space as f32;
        let mut combined = match controls.get(Dry) {
            Some(dry) => frame.map(|x| x * dry),
            None => *frame,
        };
        if let Some(space) = &mut self.space {
            let wet = space.wet(0.5 * (frame[0] + frame[1]), amount);
            combined = [combined[0] + amount * wet[0], combined[1] + amount * wet[1]];
        }
        self.sends.add(*frame, &mut combined, controls, i);
        if let Some(pass) = &mut self.pass {
            combined = pass.process(
                combined,
                controls.get(HighPassHz).unwrap_or(20.),
                controls.get(LowPassHz).unwrap_or(20000.),
                controls.get(PassResonance).unwrap_or(0.),
            );
        }
        if let Some(eq) = &mut self.eq {
            combined = eq.process(
                combined,
                controls.get(EqDb).unwrap(),
                controls.get(EqHz).unwrap_or(1500.),
                controls.get(EqQ).unwrap_or(0.8),
            );
        }
        if let Some(vowel) = &mut self.vowel {
            combined = vowel.process(
                combined,
                controls.get(VowelSound).unwrap_or(0.),
                controls.get(VowelMix).unwrap(),
            );
        }
        if let Some(comp) = &mut self.comp {
            combined = comp.process(combined, controls);
        }
        combined = inserts::color(combined, controls.get(Color).unwrap_or(0.));
        if let Some(crush) = &mut self.crush {
            combined = crush.process(combined, controls.get(Crush).unwrap());
        }
        combined = inserts::fold(combined, controls.get(Fold).unwrap_or(0.));
        combined = inserts::hard_clip(combined, controls.get(HardClip).unwrap_or(0.));
        let width = controls.get(Width).unwrap_or(layer.width as f32);
        let stereo = image(combined, width, self.coefficient, &mut self.low);
        let pan = controls
            .get(Pan)
            .filter(|&p| p != layer.pan as f32)
            .map_or(self.static_pan, |p| pan_gains(f64::from(p)));
        let gain = controls.get(Gain).unwrap_or(layer.gain as f32);
        let fade = ((len - 1 - i) as f32 / (0.25 * RATE as f32)).min(1.);
        for ch in 0..2 {
            let x = stereo[ch];
            let sample = if self.plain {
                // Unity at centre, with neither a synth DC blocker nor a
                // synth tail fade: an unedited clip preserves its PCM words.
                x * (pan[ch] / std::f32::consts::FRAC_1_SQRT_2) * gain
            } else {
                filter(&mut self.dc[ch], x, 0.0018);
                (x - self.dc[ch]) * pan[ch] * gain
            };
            // One quiet fade window can lie entirely between two echoes.
            if len - i <= 2 * RATE {
                self.meters.last_2s_peak = self.meters.last_2s_peak.max(sample.abs());
                if len - i <= RATE / 4 {
                    self.meters.fade_window_peak = self.meters.fade_window_peak.max(sample.abs());
                }
            }
            frame[ch] = if self.fades { sample * fade } else { sample };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_pan_lane_nulls_against_full_precision_static_pan() {
        let mut layer = crate::testing::ensemble().layers.remove(0);
        layer.space = 0.;
        layer.gain = 1.;
        layer.pan = 0.99999991;
        let mut dry = vec![[0.; 2]; RATE / 4 + 1];
        dry[0] = [0.75; 2];
        let mut automated = dry.clone();
        finish(&mut dry, &layer, 24000.);
        layer.lanes = serde_json::from_value(serde_json::json!([
            {"param":"pan","points":[{"beat":0,"value":layer.pan}]}
        ]))
        .unwrap();
        finish(&mut automated, &layer, 24000.);
        assert!(automated == dry);
    }

    #[test]
    fn image_and_fader_rides_follow_frame_time() {
        let mut layer = crate::testing::ensemble().layers.remove(0);
        layer.space = 0.;
        layer.lanes = serde_json::from_value(serde_json::json!([
            {"param":"width","points":[{"beat":0,"value":0,"curve":"hold"},{"beat":1,"value":1.6}]},
            {"param":"pan","points":[{"beat":0,"value":-1,"curve":"hold"},{"beat":2,"value":1}]},
            {"param":"gain","points":[{"beat":0,"value":1,"curve":"hold"},{"beat":3,"value":0}]}
        ]))
        .unwrap();
        let mut wave = vec![[0.; 2]; RATE];
        for i in [0, 5000, 9000, 13000] {
            wave[i] = [1., -1.];
        }
        finish(&mut wave, &layer, 4000.);
        assert_eq!(wave[0], [0.; 2]);
        assert!(wave[5000][0] > 1.59 && wave[5000][1] == 0.);
        assert!(wave[9000][0].abs() < 1e-6 && wave[9000][1] < -1.59);
        assert_eq!(wave[13000], [0.; 2]);
    }

    #[test]
    fn width_preserves_mid_and_only_attenuates_low_side() {
        let mut layer = crate::testing::ensemble().layers.remove(0);
        layer.space = 0.;
        layer.gain = 1.;
        let measure = |hz: f32, width, cutoff| {
            let mut l = layer.clone();
            l.width = width;
            l.bass_mono_hz = cutoff;
            let mut wave: Vec<_> = (0..RATE)
                .map(|i| {
                    let p = i as f32 * std::f32::consts::TAU / RATE as f32;
                    let m = (p * 330.).cos();
                    let s = (p * hz).sin();
                    [m + s, m - s]
                })
                .collect();
            finish(&mut wave, &l, 24000.);
            let (mut mid, mut side) = (0f64, 0f64);
            for &[a, b] in &wave[RATE / 4..RATE / 2] {
                mid += f64::from(a + b).powi(2);
                side += f64::from(a - b).powi(2);
            }
            (mid.sqrt(), side.sqrt())
        };
        let (mid, side) = measure(50., 1., 0.);
        let (narrow, low) = measure(50., 1., 200.);
        assert!((mid - narrow).abs() < 0.001 && low < side * 0.3);
        assert!(measure(4000., 1., 200.).1 > 0.95 * side);
        assert!((measure(50., 1.6, 0.).1 / side - 1.6).abs() < 0.0001);
        assert_eq!(measure(50., 0., 0.).1, 0.);
    }
}
