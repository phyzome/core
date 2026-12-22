//! Local starting points. Only the printed native operations go into an edit.
use crate::{
    control::{Curve, Point},
    edit,
    model::{Object, PPQ, Project, Synth, objects, present, tick, valid_id},
    timing,
};
use serde::{Deserialize, Serialize, de};
use serde_json::{Number, Value, json};
use std::{collections::BTreeMap, fmt};

pub(crate) fn catalog() -> Value {
    json!({
        "usage":"recipes [JSON]", "read_only":true,
        "kinds":["instrument","fx","gesture","groove","motif","level"],
        "filters":["id","kind","role","character","tags","match_values"],
        "adapt":"Select id; override layer, start/end beats (timed recipes only) or numeric values by name. gain_ranges takes bpm, ranges in seconds and either values.gain or the layer's existing gain lane points.",
        "result":"recipes[].ops is a native batch. Review with diff FILE JSON before a revision-guarded edit; no project is read.",
        "examples":[
            {"role":"answer","tags":["sparse","arp"]},
            {"kind":"gesture","character":"warm","match_values":{"from":0.4}},
            {"id":"tone_answer","layer":"line","start":4,"end":8,"values":{"to":0.62,"remaining":0.25}},
            {"id":"gain_ranges","layer":"bed","bpm":90,"ranges":[{"start":1.0,"end":2.5}],"values":{"gain":0.2,"depth_db":-9,"fade_in":0.25,"fade_out":0.5}}
        ]
    })
}

// Keep integer MIDI fields intact and reject duplicate knobs rather than
// silently taking the last value in a JSON object.
type Values = BTreeMap<String, Number>;

fn numbers<'de, D: de::Deserializer<'de>>(d: D) -> Result<Values, D::Error> {
    struct Numbers;
    impl<'de> de::Visitor<'de> for Numbers {
        type Value = Values;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object of numeric recipe values")
        }
        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Values, M::Error> {
            let mut values = Values::new();
            while let Some((key, value)) = map.next_entry()? {
                if values.insert(key, value).is_some() {
                    return Err(de::Error::custom("duplicate recipe value"));
                }
            }
            Ok(values)
        }
    }
    d.deserialize_map(Numbers)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(default, deserialize_with = "present")]
    id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "present")]
    role: Option<String>,
    #[serde(default, deserialize_with = "present")]
    character: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default, deserialize_with = "numbers")]
    match_values: Values,
    #[serde(default, deserialize_with = "present")]
    layer: Option<String>,
    #[serde(default, deserialize_with = "present")]
    start: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    end: Option<f64>,
    #[serde(default, deserialize_with = "numbers")]
    values: Values,
    // gain_ranges only.
    #[serde(default, deserialize_with = "present")]
    bpm: Option<f64>,
    #[serde(default, deserialize_with = "some_objects")]
    ranges: Option<Vec<Span>>,
    #[serde(default, deserialize_with = "some_objects")]
    points: Option<Vec<Point>>,
}

/// A time range in seconds.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Span {
    start: f64,
    end: f64,
}

fn some_objects<'de, D: de::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Vec<T>>, D::Error> {
    objects(d).map(Some)
}

#[derive(Serialize)]
struct Recipe {
    id: &'static str,
    kind: &'static str,
    role: &'static str,
    character: &'static str,
    tags: &'static [&'static str],
    intent: &'static str,
    layer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<f64>,
    values: Value,
    ops: Value,
    /// gain_ranges: where each point falls, in seconds, beats and frames.
    #[serde(skip_serializing_if = "Option::is_none")]
    placement: Option<Value>,
}

fn library() -> [Recipe; 7] {
    [
        Recipe {
            id: "felt_poly",
            kind: "instrument",
            role: "bed",
            character: "warm",
            tags: &["held", "still", "poly"],
            intent: "Round the attack without writing a pulse. Changes voice to poly; check patch reset.",
            layer: "bed".into(),
            start: None,
            end: None,
            values: json!({"tone":0.4,"attack_ms":160,"release_ms":720,"detune_cents":4,"lfo_depth":0}),
            ops: Value::Null,
            placement: None,
        },
        Recipe {
            id: "dim_echo",
            kind: "fx",
            role: "space",
            character: "dark",
            tags: &["delay", "still", "sparse"],
            intent: "A quiet, filtered echo between attacks. Replaces these lanes for the whole layer.",
            layer: "line".into(),
            start: None,
            end: None,
            values: json!({"delay_ms":375,"delay_feedback":0.19,"delay_hz":2900,"delay_send":0.09}),
            ops: Value::Null,
            placement: None,
        },
        Recipe {
            id: "tone_answer",
            kind: "gesture",
            role: "answer",
            character: "warm",
            tags: &["tone", "smooth", "held"],
            intent: "Open tone on the return, wait, then settle partway. Poly, round or velvet; match from to the original tone.",
            layer: "line".into(),
            start: Some(4.),
            end: Some(8.),
            values: json!({"from":0.4,"to":0.62,"arrive":0.375,"leave":0.625,"remaining":0.25}),
            ops: Value::Null,
            placement: None,
        },
        Recipe {
            id: "echo_answer",
            kind: "gesture",
            role: "answer",
            character: "distant",
            tags: &["delay_send", "smooth", "sparse"],
            intent: "Let one return recede into delay. Start dry; don't stack with a delay_send lane.",
            layer: "line".into(),
            start: Some(4.),
            end: Some(8.),
            values: json!({"from":0,"to":0.16,"arrive":0.375,"leave":0.625,"remaining":0.2}),
            ops: Value::Null,
            placement: None,
        },
        Recipe {
            id: "soft_anchor",
            kind: "groove",
            role: "anchor",
            character: "steady",
            tags: &["pulse", "accent", "short"],
            intent: "One short pitch, slight weight every fourth hit. A pitched part works too.",
            layer: "pulse".into(),
            start: Some(0.),
            end: Some(8.),
            values: json!({"key":36,"step":1,"gate":0.25,"vel":60,"accent":68}),
            ops: Value::Null,
            placement: None,
        },
        Recipe {
            id: "phrase_arp",
            kind: "motif",
            role: "answer",
            character: "sparse",
            tags: &["arp", "sparse", "rest", "return"],
            intent: "Use an empty line. Three broken chord tones; leave only the middle attack out on the return. Set replay omit to [] for an exact repeat.",
            layer: "line".into(),
            start: Some(0.),
            end: Some(8.),
            values: json!({"first":62,"second":69,"third":64,"gate":0.75,"vel":62,"accent":72}),
            ops: Value::Null,
            placement: None,
        },
        Recipe {
            id: "gain_ranges",
            kind: "level",
            role: "space",
            character: "receding",
            tags: &["gain", "seconds", "ranges"],
            intent: "Lower one layer's gain by depth_db over ranges given in seconds, reaching the depth at each start and leaving it after each end, as one ordinary gain lane. Needs bpm (the score's) and the layer's gain, or its existing gain lane as points to merge. The first two ops of a new lane only check that the layer has no other gain writer and leave nothing behind; diff fails with 'duplicate writer for Gain' if it has one. Their gesture id, phyzome_gain_check, is reserved: never name a gesture with the phyzome_ prefix, or this batch replaces and removes it.",
            layer: "bed".into(),
            start: None,
            end: None,
            values: json!({"gain":0.5,"depth_db":-6,"fade_in":0.25,"fade_out":0.5}),
            ops: Value::Null,
            placement: None,
        },
    ]
}

impl Recipe {
    fn matches(&self, q: &Query) -> bool {
        q.id.as_ref().is_none_or(|s| s == self.id)
            && q.kind.as_ref().is_none_or(|s| s == self.kind)
            && q.role.as_ref().is_none_or(|s| s == self.role)
            && q.character.as_ref().is_none_or(|s| s == self.character)
            && q.tags.iter().all(|s| self.tags.contains(&s.as_str()))
            && q.match_values
                .iter()
                .all(|(k, n)| self.values[k].as_f64() == n.as_f64())
    }

    fn materialize(&mut self, q: &Query) -> Result<(), String> {
        if self.id == "gain_ranges" {
            return self.gain_ranges(q);
        }
        if q.bpm.is_some() || q.ranges.is_some() || q.points.is_some() {
            return Err(format!(
                "{} does not take bpm, ranges or points; they are for gain_ranges",
                self.id
            ));
        }
        self.build(q, &q.values)?;
        let Err(e) = self.probe() else {
            return Ok(());
        };
        // Name the request value behind a refusal: the first one that is
        // refused on its own, with every other value at its default.
        for (name, n) in &q.values {
            let mut alone = library()
                .into_iter()
                .find(|r| r.id == self.id)
                .expect("the same recipe");
            let one: Values = [(name.clone(), n.clone())].into();
            if alone.build(q, &one).is_ok() && alone.probe().is_err() {
                return Err(format!(
                    "{}: values.{} = {n}: {e}",
                    self.id,
                    crate::model::clip(name)
                ));
            }
        }
        if q.values.is_empty() {
            Err(format!("{}: {e}", self.id))
        } else {
            let names: Vec<&str> = q.values.keys().map(String::as_str).collect();
            Err(format!(
                "{}: the values {} together: {e}",
                self.id,
                crate::model::names(names.into_iter())
            ))
        }
    }

    /// The recipe's ops for the query, with `values` over the defaults.
    fn build(&mut self, q: &Query, values: &Values) -> Result<(), String> {
        if let Some(layer) = &q.layer {
            if !valid_id(layer) {
                return Err(format!(
                    "layer: invalid layer id {:?}: must match {}",
                    crate::model::clip(layer),
                    crate::model::ID_PATTERN
                ));
            }
            self.layer.clone_from(layer);
        }
        let known =
            crate::model::names(self.values.as_object().unwrap().keys().map(String::as_str));
        for (name, n) in values {
            let value = self.values.get_mut(name).ok_or_else(|| {
                format!(
                    "unknown value for {}: {}; its values are {known}",
                    self.id,
                    crate::model::clip(name)
                )
            })?;
            *value = Value::Number(n.clone());
        }
        if let (Some(a), Some(b)) = (self.start, self.end) {
            let start = q.start.unwrap_or(a);
            let end = q.end.unwrap_or(start + (b - a));
            if !(0. <= start && start < end && end <= MAX_BEATS) {
                return Err(format!(
                    "start, end: expected 0 <= start < end <= {MAX_BEATS} beats, got start {start}, end {end}"
                ));
            }
            self.start = Some(start);
            self.end = Some(end);
        } else if q.start.is_some() || q.end.is_some() {
            return Err("whole-layer recipe does not take timing".into());
        }
        let layer = &self.layer;
        let v = &self.values;
        let start = self.start.unwrap_or_default();
        let end = self.end.unwrap_or_default();
        let span = end - start;
        self.ops = match self.id {
            "felt_poly" => {
                let mut ops =
                    vec![json!({"op":"set","layer":layer,"param":"voice","value":"poly"})];
                for (param, value) in v.as_object().unwrap() {
                    ops.push(json!({"op":"set","layer":layer,"param":param,"value":value}));
                }
                Value::Array(ops)
            }
            "dim_echo" => {
                let mut ops = vec![];
                for (param, value) in v.as_object().unwrap() {
                    ops.push(json!({"op":"lane","layer":layer,"lane":{
                        "param":param,"points":[{"beat":0,"value":value}]
                    }}));
                }
                Value::Array(ops)
            }
            "tone_answer" | "echo_answer" => {
                let param = if self.id == "tone_answer" {
                    "tone"
                } else {
                    "delay_send"
                };
                let arrive = v["arrive"].as_f64().unwrap();
                let leave = v["leave"].as_f64().unwrap();
                if !(0. < arrive && arrive < leave && leave < 1.) {
                    return Err("expected 0 < arrive < leave < 1 (fractions of span)".into());
                }
                json!([{"op":"gesture","layer":layer,"gesture":{
                    "id":self.id,"links":[{"param":param,"from":v["from"],"to":v["to"]}],
                    "points":[
                        {"beat":start,"value":0,"curve":"smooth"},
                        {"beat":start+arrive*span,"value":1,"curve":"hold"},
                        {"beat":start+leave*span,"value":1,"curve":"smooth"},
                        {"beat":end,"value":v["remaining"]}
                    ]
                }}])
            }
            "soft_anchor" => json!([{"op":"pattern","pattern":{
                "layer":layer,"start":start,"end":end,"step":v["step"],"key":v["key"],
                "gate":v["gate"],"rhythm":"Xxxx","vel":v["vel"],"accent":v["accent"]
            }}]),
            "phrase_arp" => {
                // Match the pattern grid's arithmetic-noise allowance at each
                // absolute endpoint. Subtract ticks, not two late beat times.
                let ppq = f64::from(PPQ);
                for beat in [start, end] {
                    let t = beat * ppq;
                    if (t - t.round()).abs() > 8. * f64::EPSILON * t {
                        return Err(format!(
                            "phrase_arp requires endpoints on the {PPQ} PPQ grid"
                        ));
                    }
                }
                let first = tick(start);
                let ticks = tick(end) - first;
                if ticks == 0 || !ticks.is_multiple_of(16) {
                    return Err("phrase_arp needs 16 equal whole-tick steps".into());
                }
                let mid = f64::from(first + ticks / 2) / ppq;
                let step = f64::from(ticks / 16) / ppq;
                json!([
                    {"op":"pattern","pattern":{"layer":layer,"start":start,"end":mid,
                        "step":step,"rhythm":".X.x.x..","order":"played",
                        "chord":[v["first"],v["second"],v["third"]],
                        "gate":v["gate"],"vel":v["vel"],"accent":v["accent"]}},
                    {"op":"capture","layer":layer,"id":self.id,"start":start,"end":mid},
                    {"op":"replay","layer":layer,"id":self.id,"start":mid,"omit":[1]}
                ])
            }
            _ => return Err(format!("unknown recipe: {}", self.id)),
        };
        Ok(())
    }

    /// No project was supplied. Check native syntax, ranges, grid and all
    /// intermediate operations on a clean target at the fastest legal tempo.
    /// Only diff on the actual take can validate existing material and locks.
    /// The error leaves out the probe's own place (its op and only layer),
    /// which the caller never sees.
    fn probe(&self) -> Result<(), String> {
        let probe: Project = serde_json::from_value(json!({
            "version":1,"title":"Recipe","bpm":300,"beats":MAX_BEATS,"seed":0,
            "layers":[{"id":self.layer,"voice":"poly","synth":Synth::for_voice("poly"),
                "gain":1,"pan":0,"tone":0.4,"space":0,"mute":false,"notes":[],"automation":[]}]
        }))
        .map_err(|e| e.to_string())?;
        edit::apply(&probe, &self.ops.to_string())
            .map(|_| ())
            .map_err(|e| strip_probe(&e, &self.layer))
    }
}

/// The query's size limit, and with an existing gain lane as `points`.
pub(crate) const MAX_QUERY: usize = 4096;
pub(crate) const MAX_QUERY_WITH_POINTS: usize = 64 << 10;

/// The longest timed recipe span, in beats: the probe score's length.
pub(crate) const MAX_BEATS: f64 = crate::model::MAX_BEATS;

/// `op N (name): layers[0] (LAYER): rest` without the probe's place.
fn strip_probe(error: &str, layer: &str) -> String {
    let rest = match error.strip_prefix("op ") {
        Some(tail) => tail.split_once("): ").map_or(error, |(_, r)| r),
        None => error,
    };
    rest.strip_prefix(&format!("layers[0] ({layer}): "))
        .unwrap_or(rest)
        .to_string()
}

/// The gain lane's smoothing: a causal 192-frame moving average, so a change
/// reaches its value exactly 191 frames after the lane does.
const SETTLE: usize = 191;
/// The duplicate-writer check's gesture id. Ids starting with `phyzome_` are
/// reserved for recipes: a layer's own gesture with this id would be replaced
/// and then removed by the batch (and `diff` would show it removed).
const GUARD: &str = "phyzome_gain_check";
pub(crate) const MAX_RANGES: usize = 64;

/// Keep `point`'s value until the next point, then jump.
fn hold(point: &mut Point) {
    point.curve = Curve::Hold;
    point.c1 = None;
    point.c2 = None;
}

fn point(beat: f64, value: f64) -> Point {
    Point {
        beat,
        value,
        curve: Curve::Linear,
        c1: None,
        c2: None,
    }
}

/// One dip: where it starts and ends, in seconds.
struct Dip {
    start: f64,
    end: f64,
}

/// A gain lane that is `existing` (or a constant `base` when there is none)
/// lowered by `factor` over each dip. The lane reaches the low value at each
/// start, after a linear ramp of `fade_in` seconds, holds it to the end, and
/// ramps back over `fade_out`. A fade of zero is a step, written with `hold`.
/// Existing points are only merged where the lane holds one value around the
/// dip (fades included); anything else is refused rather than approximated.
fn dip_lane(
    existing: &[Point],
    base: f64,
    dips: &[Dip],
    fade: (f64, f64),
    factor: f64,
    bpm: f64,
) -> Result<Vec<Point>, String> {
    let beat = |seconds: f64| seconds * bpm / 60.;
    let mut rest = existing.iter().copied().peekable();
    let mut out: Vec<Point> = vec![];
    let mut previous: Option<Point> = None;
    for d in dips {
        let (from, to) = (beat(d.start - fade.0), beat(d.end + fade.1));
        while let Some(p) = rest.next_if(|p| p.beat < from) {
            out.push(p);
            previous = Some(p);
        }
        let mut inside = vec![];
        while let Some(p) = rest.next_if(|p| p.beat <= to) {
            inside.push(p);
        }
        let value = if existing.is_empty() {
            base
        } else {
            let around: Vec<f64> = previous
                .iter()
                .chain(&inside)
                .chain(rest.peek())
                .map(|p| p.value)
                .collect();
            if around.iter().any(|v| *v != around[0]) {
                return Err(format!(
                    "the existing gain lane changes between {} s and {} s; gain_ranges only \
                     merges where that lane holds one value. Edit or remove that lane first",
                    d.start - fade.0,
                    d.end + fade.1
                ));
            }
            around[0]
        };
        let low = value * factor;
        if fade.0 > 0. {
            out.push(point(beat(d.start - fade.0), value));
        } else if let Some(last) = out.last_mut() {
            hold(last);
        } else if d.start > 0. {
            let mut first = point(0., value);
            hold(&mut first);
            out.push(first);
        }
        out.push(point(beat(d.start), low));
        if fade.1 > 0. {
            out.push(point(beat(d.end), low));
            out.push(point(beat(d.end + fade.1), value));
        } else {
            hold(out.last_mut().unwrap());
            out.push(point(beat(d.end), value));
        }
    }
    out.extend(rest);
    Ok(out)
}

impl Recipe {
    /// Ranges in seconds as a gain lane. No project is read, so the tempo and
    /// the layer's gain (or its existing gain lane) come with the query.
    fn gain_ranges(&mut self, q: &Query) -> Result<(), String> {
        if q.start.is_some() || q.end.is_some() {
            return Err("gain_ranges takes ranges in seconds, not start and end beats".into());
        }
        let selected = q.id.is_some();
        // Listing without an id shows the example, never a default to apply.
        let (bpm, dips) = if selected {
            let bpm = q
                .bpm
                .ok_or("gain_ranges needs bpm: the score's tempo (no project is read)")?;
            let ranges = q
                .ranges
                .as_ref()
                .ok_or("gain_ranges needs ranges: [{\"start\":s,\"end\":s}] in seconds")?;
            if q.layer.is_none() {
                return Err("gain_ranges needs layer".into());
            }
            let dips: Vec<Dip> = ranges
                .iter()
                .map(|r| Dip {
                    start: r.start,
                    end: r.end,
                })
                .collect();
            (bpm, dips)
        } else {
            (120., vec![Dip { start: 1., end: 2. }])
        };
        if let Some(layer) = &q.layer {
            if !valid_id(layer) {
                return Err("invalid layer id".into());
            }
            self.layer.clone_from(layer);
        }
        let merge = q.points.is_some();
        let existing = q.points.as_deref().unwrap_or_default();
        if selected && q.points.is_none() && !q.values.contains_key("gain") {
            return Err(
                "gain_ranges needs values.gain, the layer's current gain (inspect FILE), \
                 or points: its existing gain lane"
                    .into(),
            );
        }
        if q.points.is_some() && q.values.contains_key("gain") {
            return Err("with points, the existing lane gives the gain; omit values.gain".into());
        }
        for (name, n) in &q.values {
            let value = self
                .values
                .get_mut(name)
                .ok_or_else(|| {
                    format!(
                        "unknown value for gain_ranges: {}; its values are gain, depth_db, fade_in, fade_out",
                        crate::model::clip(name)
                    )
                })?;
            *value = Value::Number(n.clone());
        }
        if q.points.is_some() {
            self.values.as_object_mut().unwrap().remove("gain");
        }
        let v = |name: &str| self.values[name].as_f64().unwrap_or_default();
        let (gain, depth, fade_in, fade_out) =
            (v("gain"), v("depth_db"), v("fade_in"), v("fade_out"));
        if !(30. ..=300.).contains(&bpm) {
            return Err("bpm must be in 30..=300".into());
        }
        if !(merge || (gain > 0. && gain <= 2.)) {
            return Err("gain must be in 0..=2 and above 0".into());
        }
        if !(-60. ..0.).contains(&depth) {
            return Err("depth_db must be below 0 and at least -60".into());
        }
        let fpb = timing::frames_per_beat(bpm);
        let frame = |seconds: f64| timing::frame(seconds * bpm / 60., fpb);
        for (name, fade) in [("fade_in", fade_in), ("fade_out", fade_out)] {
            if !(0. ..=10.).contains(&fade) {
                return Err(format!("{name} must be in 0..=10 seconds"));
            }
            if fade > 0. && frame(fade) == 0 {
                return Err(format!("{name} must be 0 or at least one frame"));
            }
        }
        if dips.is_empty() || dips.len() > MAX_RANGES {
            return Err(format!("expected 1..={MAX_RANGES} ranges"));
        }
        // A probe score at this tempo, as long as any score may be, carrying
        // the given lane: it checks the points exactly as a lane is checked
        // (1-1024 finite points in order on distinct frames, values 0-2).
        // Only diff on the actual take can check the real layer.
        let longest = crate::model::most_beats(bpm);
        let mut lanes = vec![];
        if merge {
            lanes.push(json!({"param": "gain", "points": existing}));
        }
        let probe: Project = serde_json::from_value(json!({
            "version":1,"title":"Recipe","bpm":bpm,"beats":longest,"seed":0,
            "layers":[{"id":self.layer,"voice":"poly","synth":Synth::for_voice("poly"),
                "gain":if merge { 1. } else { gain },"pan":0,"tone":0.4,"space":0,
                "mute":false,"notes":[],"automation":[],"lanes":lanes}]
        }))
        .map_err(|e| format!("gain_ranges: {e}"))?;
        // The probe's own location (its only layer, its only lane) is the
        // query's `points`: say it that way.
        let probe_lane = format!("layers[0] ({}): lanes[0] (gain): ", self.layer);
        probe
            .validate()
            .map_err(|e| format!("gain_ranges points: {}", e.replacen(&probe_lane, "", 1)))?;
        // Exactly the base until, exactly the depth from and until, and
        // exactly the base again from, for each range.
        let mut placement = vec![];
        let mut last_base_from = None;
        for d in &dips {
            if !(d.start.is_finite() && d.end.is_finite() && 0. <= d.start && d.start < d.end) {
                return Err("each range needs 0 <= start < end, in seconds".into());
            }
            if d.start - fade_in < 0. {
                return Err(format!(
                    "the range {}..{} s would start its {fade_in} s fade before 0 s; \
                     use fade_in 0 for a range that starts the piece",
                    d.start, d.end
                ));
            }
            // Lane points lie within the score, which has a longest length.
            let last = d.end + fade_out;
            if last * bpm / 60. > longest {
                return Err(format!(
                    "the range {}..{} s ends, with its fade, at {last} s (beat {}); at {bpm} BPM a \
                     score lasts at most {} s (beat {longest}), and diff checks the points against \
                     the score's own length",
                    d.start,
                    d.end,
                    last * bpm / 60.,
                    crate::model::MAX_SCORE_SECONDS
                ));
            }
            // A step at frame 0 is the lane's first value: the smoothing
            // starts there, so the gain is at depth from the first frame.
            let from_start = fade_in == 0. && frame(d.start) == 0;
            let base_until = if from_start {
                None
            } else if fade_in > 0. {
                Some(frame(d.start - fade_in))
            } else {
                Some(frame(d.start) - 1)
            };
            let depth_from = if from_start {
                0
            } else {
                frame(d.start) + SETTLE
            };
            let depth_until = if fade_out > 0. {
                frame(d.end)
            } else {
                frame(d.end) - 1
            };
            let base_from = frame(d.end + fade_out) + SETTLE;
            if depth_until < depth_from {
                return Err(format!(
                    "the range {}..{} s is shorter than the 4 ms a gain lane takes to settle",
                    d.start, d.end
                ));
            }
            if last_base_from.is_some_and(|b| base_until.is_none_or(|u| u < b)) {
                return Err(
                    "ranges must be in order and, with their fades, at least 4 ms apart".into(),
                );
            }
            last_base_from = Some(base_from);
            let at = |f: usize| json!({"frame": f, "seconds": timing::frame_seconds(f)});
            placement.push(json!({"start": d.start, "end": d.end,
                "base_until": base_until.map(at), "depth_from": at(depth_from),
                "depth_until": at(depth_until), "base_from": at(base_from)}));
        }
        let factor = 10f64.powf(depth / 20.);
        let points = dip_lane(existing, gain, &dips, (fade_in, fade_out), factor, bpm)?;
        let lane = json!({"param": "gain", "points": points});
        let layer = &self.layer;
        self.ops = if !merge {
            // The first two ops only check that nothing else writes gain: a
            // gain-linked gesture next to a gain lane or another gain gesture
            // fails validation. They leave nothing behind. `edit` has no "add
            // only if absent", so the id is reserved (the `phyzome_` prefix).
            json!([
                {"op":"gesture","layer":layer,"gesture":{"id":GUARD,
                    "links":[{"param":"gain","from":0,"to":1}],"points":[{"beat":0,"value":0}]}},
                {"op":"remove_gesture","layer":layer,"id":GUARD},
                {"op":"lane","layer":layer,"lane":lane}
            ])
        } else {
            // remove_lane fails unless a gain lane exists, then the merge replaces it.
            json!([
                {"op":"remove_lane","layer":layer,"param":"gain"},
                {"op":"lane","layer":layer,"lane":lane}
            ])
        };
        let points: Vec<Value> = points
            .iter()
            .map(|p| {
                let f = timing::frame(p.beat, fpb);
                json!({"beat": p.beat, "frame": f, "seconds": timing::frame_seconds(f), "value": p.value})
            })
            .collect();
        self.placement = Some(json!({"bpm": bpm, "ranges": placement, "points": points,
            "note": "exact values of the smoothed gain: base until base_until (null when the gain is at depth from the first frame), the depth from depth_from to depth_until, the base again from base_from (all inclusive)"}));
        edit::apply(&probe, &self.ops.to_string())
            .map_err(|e| format!("gain_ranges: {}", strip_probe(&e, &self.layer)))?;
        Ok(())
    }
}

/// The recipe ids, for `schema`.
pub(crate) fn ids() -> Vec<&'static str> {
    library().iter().map(|r| r.id).collect()
}

pub(crate) fn list(input: &str) -> Result<Value, String> {
    // An existing gain lane can hold 1024 points; every other query is small.
    if input.len() > MAX_QUERY_WITH_POINTS {
        return Err("recipe query exceeds 64 KiB".into());
    }
    let q = serde_json::from_str::<Object<Query>>(input)
        .map_err(|e| {
            format!(
                "invalid recipe query: {}",
                crate::schema::explain("recipes", input, &e)
            )
        })?
        .0;
    if input.len() > MAX_QUERY && q.points.is_none() {
        return Err("recipe query exceeds 4096 bytes (64 KiB with points)".into());
    }
    if q.id.is_none()
        && (q.layer.is_some()
            || q.start.is_some()
            || q.end.is_some()
            || !q.values.is_empty()
            || q.bpm.is_some()
            || q.ranges.is_some()
            || q.points.is_some())
    {
        return Err("select a recipe id before adapting it".into());
    }
    let mut recipes = vec![];
    for mut recipe in library().into_iter().filter(|r| r.matches(&q)) {
        recipe.materialize(&q)?;
        recipes.push(recipe);
    }
    if q.id.is_some() && recipes.is_empty() {
        return Err("no matching recipe for requested id and filters".into());
    }
    Ok(json!({"recipes":recipes}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Cursor, Param};

    fn take(bpm: f64, lanes: Value) -> Project {
        serde_json::from_value(json!({
            "version":1,"title":"Dips","bpm":bpm,"beats":16,"seed":1,
            "layers":[{"id":"bed","voice":"pad","gain":0.2,"pan":0,"tone":0.4,"space":0,
                "mute":false,"notes":[{"beat":0,"len":16,"key":50,"vel":70}],"automation":[],
                "lanes":lanes}]
        }))
        .unwrap()
    }

    fn recipe(q: Value) -> Result<Value, String> {
        list(&q.to_string()).map(|r| r["recipes"][0].clone())
    }

    /// The smoothed gain the renderer applies, frame by frame.
    fn gains(p: &Project, frames: usize) -> Vec<f32> {
        let mut cursor = Cursor::new(&p.layers[0], timing::frames_per_beat(p.bpm));
        (0..frames)
            .map(|_| {
                cursor.advance();
                cursor.get(Param::Gain).unwrap()
            })
            .collect()
    }

    fn frame_at(v: &Value) -> usize {
        v["frame"].as_u64().unwrap() as usize
    }

    /// The trajectory is exactly what `placement` says, range by range.
    fn check(p: &Project, r: &Value, base: f32, low: f32) {
        let g = gains(p, 16 * 48_000);
        let mut from = 0;
        for range in r["placement"]["ranges"].as_array().unwrap() {
            let (a, b) = (
                frame_at(&range["depth_from"]),
                frame_at(&range["depth_until"]),
            );
            if range["base_until"].is_null() {
                // At depth from the very first frame.
                assert_eq!(a, 0, "{range}");
            } else {
                let until = frame_at(&range["base_until"]);
                assert!(g[from..=until].iter().all(|x| *x == base), "{range}");
                assert_ne!(g[until + 1], base, "moves right after {until}");
                assert_ne!(g[a - 1], low);
            }
            assert!(g[a..=b].iter().all(|x| *x == low), "{range}");
            assert_ne!(g[b + 1], low);
            from = frame_at(&range["base_from"]);
            assert_ne!(g[from - 1], base);
        }
        assert!(g[from..].iter().all(|x| *x == base));
    }

    #[test]
    fn ranges_in_seconds_become_one_gain_lane_placed_to_the_frame() {
        for (fade_in, fade_out) in [(0.25, 0.5), (0., 0.), (0.1, 0.), (0., 0.3)] {
            let r = recipe(json!({"id":"gain_ranges","layer":"bed","bpm":97.3,
                "ranges":[{"start":1.0,"end":2.5},{"start":4.0,"end":5.25}],
                "values":{"gain":0.2,"depth_db":-9,"fade_in":fade_in,"fade_out":fade_out}}))
            .unwrap();
            let p = edit::apply(&take(97.3, json!([])), &r["ops"].to_string()).unwrap();
            // Only a gain lane was added; the check gesture left nothing.
            assert!(p.layers[0].gestures.is_empty());
            assert_eq!(p.layers[0].lanes.len(), 1);
            let low = (0.2 * 10f64.powf(-9. / 20.)) as f32;
            check(&p, &r, 0.2, low);
            // The depth is reached at the frame each start implies.
            let first = &r["placement"]["ranges"][0];
            assert_eq!(frame_at(&first["depth_from"]), 48_000 + 191);
            assert_eq!(
                frame_at(&first["depth_until"]),
                if fade_out > 0. { 120_000 } else { 119_999 }
            );
        }
    }

    #[test]
    fn an_existing_gain_writer_is_refused_or_merged_where_it_holds_still() {
        let q = json!({"id":"gain_ranges","layer":"bed","bpm":60,"ranges":[{"start":2,"end":3}],
            "values":{"gain":0.2,"depth_db":-6,"fade_in":0.2,"fade_out":0.2}});
        let r = recipe(q).unwrap();
        // A layer that already has a gain lane: the new-lane batch fails.
        let lane = json!([{"param":"gain","points":[{"beat":0,"value":0.3},{"beat":10,"value":0.3},{"beat":12,"value":0.1}]}]);
        let err = edit::apply(&take(60., lane.clone()), &r["ops"].to_string()).unwrap_err();
        assert!(err.contains("duplicate writer for Gain"), "{err}");
        // A gain gesture is a writer too.
        let gesture = take(60., json!([]));
        let mut gesture = gesture;
        gesture.layers[0].gestures = serde_json::from_value(json!([{"id":"swell",
            "links":[{"param":"gain","from":0.1,"to":0.3}],"points":[{"beat":0,"value":0}]}]))
        .unwrap();
        assert!(
            edit::apply(&gesture, &r["ops"].to_string())
                .unwrap_err()
                .contains("duplicate writer")
        );
        // Given that lane's points, the dip is merged and the rest kept.
        let points = lane[0]["points"].clone();
        let r = recipe(
            json!({"id":"gain_ranges","layer":"bed","bpm":60,"ranges":[{"start":2,"end":3}],
            "points":points,"values":{"depth_db":-6,"fade_in":0.2,"fade_out":0.2}}),
        )
        .unwrap();
        assert!(r["values"].get("gain").is_none());
        let p = edit::apply(&take(60., lane), &r["ops"].to_string()).unwrap();
        let merged = &p.layers[0].lanes[0].points;
        let beats: Vec<f64> = merged.iter().map(|p| p.beat).collect();
        assert_eq!(beats, [0., 1.8, 2., 3., 3.2, 10., 12.]);
        let low = (0.3 * 10f64.powf(-6. / 20.)) as f32;
        let g = gains(&p, 13 * 48_000);
        assert!(g[..=86_400].iter().all(|x| *x == 0.3));
        assert!(g[96_000 + 191..=144_000].iter().all(|x| *x == low));
        assert!(g[153_600 + 191..=480_000].iter().all(|x| *x == 0.3));
        assert_eq!(g[576_000 + 191], 0.1);
        // The merge is refused where the existing lane moves.
        let err = recipe(
            json!({"id":"gain_ranges","layer":"bed","bpm":60,"ranges":[{"start":9,"end":11}],
            "points":points,"values":{"depth_db":-6}}),
        )
        .unwrap_err();
        assert!(err.contains("changes between"), "{err}");
        // Without a gain lane, the merge batch fails instead of inventing one.
        let r = recipe(
            json!({"id":"gain_ranges","layer":"bed","bpm":60,"ranges":[{"start":2,"end":3}],
            "points":[{"beat":0,"value":0.2}]}),
        )
        .unwrap();
        assert!(
            edit::apply(&take(60., json!([])), &r["ops"].to_string())
                .unwrap_err()
                .contains("unknown lane")
        );
    }

    #[test]
    fn gain_ranges_requests_are_strict() {
        let ok = json!({"id":"gain_ranges","layer":"bed","bpm":90,"ranges":[{"start":1,"end":2}],"values":{"gain":0.2}});
        assert!(recipe(ok.clone()).is_ok());
        for (change, why) in [
            (json!({"bpm":null}), "invalid recipe query"),
            (json!({"bpm":20}), "bpm must be"),
            (json!({"values":{}}), "needs values.gain"),
            (json!({"values":{"gain":0.2,"depth":-3}}), "unknown value"),
            (json!({"values":{"gain":0.2,"depth_db":0}}), "depth_db"),
            (json!({"values":{"gain":3}}), "gain must be"),
            (
                json!({"values":{"gain":0.2,"fade_in":1.5}}),
                "fade before 0 s",
            ),
            (
                json!({"ranges":[{"start":100,"end":360}],"values":{"gain":0.2,"fade_out":0.5}}),
                "ends, with its fade, at 360.5 s (beat 540.75); at 90 BPM a score lasts at most 360 s (beat 540)",
            ),
            (
                json!({"points":[{"beat":5,"value":0.2},{"beat":1,"value":0.2}],"values":{}}),
                "gain_ranges points: points[1]: native points must increase on distinct frames",
            ),
            (
                json!({"points":[],"values":{}}),
                "gain_ranges points: points: expected 1..=1024 points",
            ),
            (
                json!({"points":[{"beat":0,"value":2.5}],"values":{}}),
                "gain_ranges points: points[0].value (the range of gain) must be in 0..=2",
            ),
            (
                json!({"points":[{"beat":-1,"value":0.2}],"values":{}}),
                "gain_ranges points: points[0].beat must be in",
            ),
            (
                json!({"values":{"gain":0.2,"fade_in":0.00001}}),
                "at least one frame",
            ),
            (json!({"ranges":[]}), "1..=64 ranges"),
            (json!({"ranges":[{"start":2,"end":1}]}), "0 <= start < end"),
            (
                json!({"ranges":[{"start":1,"end":1.002}]}),
                "shorter than the 4 ms",
            ),
            (
                json!({"ranges":[{"start":1,"end":2},{"start":2.2,"end":3}]}),
                "at least 4 ms apart",
            ),
            (
                json!({"ranges":[{"start":3,"end":4},{"start":1,"end":2}]}),
                "in order",
            ),
            (
                json!({"ranges":[{"start":1,"end":2,"fade":1}]}),
                "unknown field",
            ),
            (json!({"ranges":[[1,2]]}), "invalid recipe query"),
            (json!({"start":1}), "not start and end beats"),
            (
                json!({"points":[{"beat":0,"value":0.2}]}),
                "omit values.gain",
            ),
            (json!({"layer":"Bed"}), "invalid layer id"),
        ] {
            let mut q = ok.clone();
            for (k, v) in change.as_object().unwrap() {
                q[k] = v.clone();
            }
            let err = recipe(q.clone()).unwrap_err();
            assert!(err.contains(why), "{q}: {err}");
        }
        for missing in ["bpm", "ranges", "layer"] {
            let mut q = ok.clone();
            q.as_object_mut().unwrap().remove(missing);
            assert!(recipe(q).unwrap_err().contains(&format!("needs {missing}")));
        }
        let err = recipe(json!({"id":"dim_echo","bpm":90})).unwrap_err();
        assert!(err.contains("for gain_ranges"), "{err}");
        assert!(
            list(r#"{"bpm":90}"#)
                .unwrap_err()
                .contains("select a recipe id")
        );
    }

    #[test]
    fn a_range_from_the_first_frame_is_at_depth_from_the_first_frame() {
        let r = recipe(json!({"id":"gain_ranges","layer":"bed","bpm":97.3,
            "ranges":[{"start":0,"end":1},{"start":4,"end":16. * 60. / 97.3}],
            "values":{"gain":0.2,"depth_db":-12,"fade_in":0,"fade_out":0}}))
        .unwrap();
        let first = &r["placement"]["ranges"][0];
        assert!(first["base_until"].is_null());
        assert_eq!(first["depth_from"]["frame"], 0);
        let p = edit::apply(&take(97.3, json!([])), &r["ops"].to_string()).unwrap();
        let low = (0.2 * 10f64.powf(-12. / 20.)) as f32;
        let g = gains(&p, 16 * 48_000);
        assert_eq!(g[0], low);
        check(&p, &r, 0.2, low);
        // The second range ends on the score's last beat: its points are valid.
        assert_eq!(p.layers[0].lanes[0].points.last().unwrap().beat, 16.);
    }

    #[test]
    fn the_query_lists_exactly_the_schemas_fields() {
        crate::schema::check::assert_fields::<Query>("recipes", "", json!({}));
        crate::schema::check::assert_fields::<Span>(
            "recipes",
            "/properties/ranges/items",
            json!({}),
        );
    }

    #[test]
    fn the_guard_uses_a_reserved_id_and_leaves_nothing() {
        let r = recipe(json!({"id":"gain_ranges","layer":"bed","bpm":90,
            "ranges":[{"start":1,"end":2}],"values":{"gain":0.2}}))
        .unwrap();
        assert_eq!(r["ops"][0]["gesture"]["id"], GUARD);
        assert_eq!(r["ops"][1]["id"], GUARD);
        assert!(GUARD.starts_with("phyzome_"));
        assert!(r["intent"].as_str().unwrap().contains("phyzome_gain_check"));
        let p = edit::apply(&take(90., json!([])), &r["ops"].to_string()).unwrap();
        assert!(p.layers[0].gestures.is_empty());
    }
}
