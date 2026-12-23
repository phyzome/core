//! Native automation anchored in score beats, independent of MIDI CC1.
//! Curves interpolate in elapsed frames between the mapped anchors.
use crate::model::{Layer, object, objects, present, range, valid_id};
use serde::{Deserialize, Serialize, ser::SerializeMap};
use serde_json::{Value, json};

mod cursor;
mod params;
pub use cursor::Cursor;
pub(crate) use cursor::follow;
pub(crate) use params::ANALOG;
pub use params::{Param, catalog};

pub(crate) const MAX_POINTS: usize = 16384;
pub(crate) const MAX_CURVE: usize = 1024;
/// The wire names of `Curve`, for `schema`.
pub(crate) const CURVES: [&str; 6] = ["linear", "hold", "smooth", "exponential", "log", "bezier"];

// One table for defaults, sparse persistence, validation and discovery.
macro_rules! performance_fields {
    ($($name:ident: $ty:ty, $min:expr, $max:expr, $default:expr, $unit:literal, $scale:literal, $voices:expr;)+) => {
        #[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
        #[serde(default, deny_unknown_fields)]
        pub struct Performance {
            pub stable: bool,
            pub legato: bool,
            pub lfo_restart: bool,
            $(pub $name: $ty,)+
        }

        impl Default for Performance {
            fn default() -> Self {
                Self { stable: false, legato: false, lfo_restart: false, $($name: $default,)+ }
            }
        }

        impl Serialize for Performance {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let mut map = s.serialize_map(None)?;
                if self.stable { map.serialize_entry("stable", &true)?; }
                if self.legato { map.serialize_entry("legato", &true)?; }
                if self.lfo_restart { map.serialize_entry("lfo_restart", &true)?; }
                $(if self.$name != $default {
                    map.serialize_entry(stringify!($name), &self.$name)?;
                })+
                map.end()
            }
        }

        impl Performance {
            pub(crate) fn catalog() -> Value {
                let mut fields = json!({
                    "stable": {"default":false,"voices":crate::model::VOICES.iter().filter(|v| !matches!(**v, "audio" | "group")).collect::<Vec<_>>()},
                    "legato": {"default":false,"voices":ANALOG},
                    "lfo_restart": {"default":false,"voices":ANALOG},
                });
                // One insert each: a single literal outgrows the macro recursion limit.
                $(fields[stringify!($name)] = json!({
                    "min":$min,"max":$max,"default":$default,"unit":$unit,"scale":$scale,"voices":$voices
                });)+
                fields
            }
            /// The least and the most of a field, by its name.
            pub(crate) fn limit(name: &str) -> (f64, f64) {
                match name {
                    $(stringify!($name) => (f64::from($min), f64::from($max)),)+
                    _ => unreachable!("no performance.{name}"),
                }
            }
            fn validate(self, voice: &str) -> Result<(), String> {
                if self.legato && !ANALOG.contains(&voice) {
                    return Err(format!(
                        "performance.legato requires poly, round or velvet; this layer's voice is {voice}"
                    ));
                }
                if self.lfo_restart && !ANALOG.contains(&voice) {
                    return Err(format!(
                        "performance.lfo_restart requires poly, round or velvet; this layer's voice is {voice}"
                    ));
                }
                if self.lfo_start != 0. && !self.lfo_restart {
                    return Err("performance.lfo_start requires lfo_restart: set lfo_restart true, or lfo_start 0".into());
                }
                if self.glide_ms != 0. && !self.legato {
                    return Err("performance.glide_ms requires legato: set legato true, or glide_ms 0".into());
                }
                $(
                    range(concat!("performance.", stringify!($name)), f64::from(self.$name),
                        f64::from($min), f64::from($max))?;
                    if self.$name != $default && !$voices.contains(&voice) {
                        return Err(format!(
                            "performance.{} unavailable on {voice}; it needs one of {} (or its default {})",
                            stringify!($name),
                            $voices.join(", "),
                            $default
                        ));
                    }
                )+
                Ok(())
            }
        }
    }
}

performance_fields! {
    glide_ms: f64, 0., 2000., 0., "ms", "linear", ANALOG;
    decay_ms: f64, 1., 5000., 250., "ms", "log", ANALOG;
    sustain: f64, 0., 1., 1., "fraction", "linear", ANALOG;
    filter_attack_ms: f64, 1., 2500., 10., "ms", "log", ANALOG;
    filter_decay_ms: f64, 1., 5000., 300., "ms", "log", ANALOG;
    filter_sustain: f64, 0., 1., 0., "fraction", "linear", ANALOG;
    filter_release_ms: f64, 10., 3000., 200., "ms", "log", ANALOG;
    filter_octaves: f64, -5., 5., 0., "octaves", "linear", ANALOG;
    drift: f64, 0., 1., 1., "factor", "linear", ANALOG;
    scoop: f64, 0., 1., 1., "factor", "linear", ANALOG;
    stack: f64, 0., 1., 1., "factor", "linear", ["poly", "velvet"];
    gear_num: u8, 1, 16, 1, "integer", "linear", ANALOG;
    gear_den: u8, 1, 16, 1, "integer", "linear", ANALOG;
    gear_phase: f64, 0., 1., 0., "cycles", "linear", ANALOG;
    gear_mix: f64, 0., 1., 0., "fraction", "linear", ANALOG;
    mod_attack_ms: f64, 1., 2500., 10., "ms", "log", ANALOG;
    mod_decay_ms: f64, 1., 5000., 300., "ms", "log", ANALOG;
    mod_sustain: f64, 0., 1., 0., "fraction", "linear", ANALOG;
    mod_release_ms: f64, 10., 3000., 200., "ms", "log", ANALOG;
    mod_pitch_semitones: f64, -12., 12., 0., "semitones", "linear", ANALOG;
    mod_cutoff_octaves: f64, -5., 5., 0., "octaves", "linear", ANALOG;
    mod_resonance: f64, -1., 1., 0., "fraction", "linear", ANALOG;
    mod_fm_index: f64, -2., 2., 0., "rad", "linear", ANALOG;
    mod_level_db: f64, -24., 24., 0., "dB", "linear", ANALOG;
    fm_index: f64, 0., 2., 0., "rad", "linear", ANALOG;
    mod_filter: f64, 0., 1., 0., "fraction", "linear", ANALOG;
    cutoff_tracking: f64, 0., 2., 0., "factor", "linear", ANALOG;
    vel_cutoff_octaves: f64, -5., 5., 0., "octaves", "linear", ANALOG;
    vel_fm_index: f64, -2., 2., 0., "rad", "linear", ANALOG;
    vel_mod_amount: f64, 0., 1., 0., "fraction", "linear", ANALOG;
    noise_level: f64, 0., 1., 0., "fraction", "linear", ANALOG;
    noise_attack_ms: f64, 1., 2500., 10., "ms", "log", ANALOG;
    noise_decay_ms: f64, 1., 5000., 300., "ms", "log", ANALOG;
    lfo_start: f64, 0., 1., 0., "cycles", "linear", ANALOG;
}

pub(crate) fn default_performance(p: &Option<Performance>) -> bool {
    p.as_ref().is_none_or(|v| *v == Performance::default())
}

pub(crate) fn performance<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Performance>, D::Error> {
    let p: Performance = object(d)?;
    Ok((p != Performance::default()).then_some(p))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lane {
    pub param: Param,
    #[serde(deserialize_with = "objects")]
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gesture {
    pub id: String,
    #[serde(deserialize_with = "objects")]
    pub points: Vec<Point>,
    #[serde(deserialize_with = "objects")]
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub param: Param,
    pub from: f64,
    pub to: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub beat: f64,
    pub value: f64,
    #[serde(
        default,
        skip_serializing_if = "Curve::linear",
        deserialize_with = "curve"
    )]
    pub curve: Curve,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub c1: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub c2: Option<f64>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    #[default]
    Linear,
    Hold,
    Smooth,
    Exponential,
    Log,
    Bezier,
}

impl Curve {
    fn linear(&self) -> bool {
        *self == Self::Linear
    }

    /// The wire name.
    fn name(self) -> &'static str {
        CURVES[self as usize]
    }
}

fn curve<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Curve, D::Error> {
    Curve::deserialize(serde::de::value::StringDeserializer::new(
        String::deserialize(d)?,
    ))
}

pub(crate) fn validate(
    layer: &Layer,
    beats: f64,
    clock: crate::tempo::Clock<'_>,
    total: &mut usize,
) -> Result<(), String> {
    if let Some(p) = layer.performance {
        p.validate(&layer.voice)?;
    }
    let mut written: [Option<String>; Param::ALL.len()] = std::array::from_fn(|_| None);
    let mut claim = |param: Param, by: String| {
        let spec = param.spec();
        if !spec.voices.contains(&layer.voice.as_str()) {
            return Err(format!(
                "{by}: {param:?} unavailable on {}: {} needs one of {}",
                layer.voice,
                param.id(),
                spec.voices.join(", ")
            ));
        }
        if let Some(first) = written[param as usize].replace(by.clone()) {
            return Err(format!(
                "{by}: duplicate writer for {param:?}: {first} already writes {}; one lane or gesture link per target",
                param.id()
            ));
        }
        Ok(spec)
    };
    let mut check = |points: &[Point], min: f64, max: f64, range_of: &str| -> Result<(), String> {
        if !(1..=MAX_CURVE).contains(&points.len()) {
            return Err(format!(
                "points: expected 1..={MAX_CURVE} points, got {}",
                points.len()
            ));
        }
        *total += points.len();
        if *total > MAX_POINTS {
            return Err(format!(
                "points: maximum {MAX_POINTS} native points per project, {} with these",
                *total
            ));
        }
        let mut prev = None;
        for (i, p) in points.iter().enumerate() {
            range(&format!("points[{i}].beat"), p.beat, 0., beats)?;
            range(
                &format!("points[{i}].value ({range_of})"),
                p.value,
                min,
                max,
            )?;
            let frame = clock.frame(p.beat);
            if prev.is_some_and(|last| frame <= last) {
                return Err(format!(
                    "points[{i}]: native points must increase on distinct frames; beat {} is not after the previous point",
                    p.beat
                ));
            }
            prev = Some(frame);
            match (p.curve, p.c1, p.c2) {
                (Curve::Bezier, Some(a), Some(b)) => {
                    range(&format!("points[{i}].c1"), a, 0., 1.)?;
                    range(&format!("points[{i}].c2"), b, 0., 1.)?;
                }
                (Curve::Bezier, ..) => {
                    return Err(format!(
                        "points[{i}]: bezier requires c1 and c2 (each 0..=1)"
                    ));
                }
                (_, None, None) => {}
                _ => {
                    return Err(format!(
                        "points[{i}]: only bezier takes c1 and c2; this point's curve is {}",
                        p.curve.name()
                    ));
                }
            }
        }
        if !points.last().unwrap().curve.linear() {
            return Err(format!(
                "points[{}].curve: last point has no outgoing curve; omit curve (linear) on the last point",
                points.len() - 1
            ));
        }
        Ok(())
    };
    for (i, lane) in layer.lanes.iter().enumerate() {
        let here = format!("lanes[{i}] ({})", lane.param.id());
        let spec = claim(lane.param, here.clone())?;
        check(
            &lane.points,
            spec.min,
            spec.max,
            &format!("the range of {}", lane.param.id()),
        )
        .map_err(|e| format!("{here}: {e}"))?;
    }
    let mut ids = std::collections::HashSet::new();
    for (i, g) in layer.gestures.iter().enumerate() {
        if !valid_id(&g.id) {
            return Err(format!(
                "gestures[{i}]: {}",
                crate::model::id_rule("gesture", &g.id)
            ));
        }
        let here = format!("gestures[{i}] ({})", g.id);
        if !ids.insert(&g.id) {
            return Err(format!(
                "{here}: expected unique gesture id and nonempty links; {:?} is used twice",
                g.id
            ));
        }
        if g.links.is_empty() {
            return Err(format!(
                "{here}: links: expected unique gesture id and nonempty links: at least 1 link, got 0"
            ));
        }
        check(&g.points, 0., 1., "gesture position").map_err(|e| format!("{here}: {e}"))?;
        for (k, link) in g.links.iter().enumerate() {
            let spec = claim(
                link.param,
                format!("{here}: links[{k}] ({})", link.param.id()),
            )?;
            let of = link.param.id();
            range(
                &format!("{here}: links[{k}].from (the range of {of})"),
                link.from,
                spec.min,
                spec.max,
            )?;
            range(
                &format!("{here}: links[{k}].to (the range of {of})"),
                link.to,
                spec.min,
                spec.max,
            )?;
            if link.from == link.to {
                return Err(format!(
                    "{here}: links[{k}]: gesture link needs distinct endpoints; from and to are both {}",
                    link.from
                ));
            }
        }
    }
    Ok(())
}
