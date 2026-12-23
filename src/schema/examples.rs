//! Worked examples for `schema`, one list per input. They form one story:
//! the first `new` request, then the `edit` batch (every op, each valid after
//! the ops before it), then the other requests, which suit that edited score
//! (100 BPM, 32 beats, layers pad, bass, lead and keys) with a take named `a`
//! saved from it. Tests run each through the binary.
use serde_json::{Map, Value, json};

pub(crate) fn all() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("project".into(), json!([project()]));
    m.insert(
        "snap".into(),
        json!([{"root":0,"scale":"major","hysteresis_cents":10,"max_cents":120,
            "retune_ms":50,"strength":0.75,"vibrato":0.8}]),
    );
    m.insert(
        "new".into(),
        json!([
            {"title": "First light", "bpm": 96, "beats": 32, "seed": 7, "layers": [
                {"id": "pad", "voice": "pad", "gain": 0.6, "pan": -0.1, "tone": 0.45, "space": 0.5},
                {"id": "bass", "voice": "round"},
                {"id": "lead", "voice": "pluck", "pan": -0.2}]},
            {"title": "Sketch", "bpm": 120, "bars": 8, "beats_per_bar": 3, "seed": 0,
             "layers": [{"id": "keys", "voice": "poly"}]}
        ]),
    );
    m.insert("edit".into(), json!([edit_batch()]));
    m.insert(
        "recipes".into(),
        json!([
            {"kind": "gesture", "character": "warm", "match_values": {"from": 0.4}},
            {"role": "answer", "tags": ["sparse", "arp"]},
            {"id": "tone_answer", "layer": "keys", "start": 4, "end": 8, "values": {"to": 0.62, "remaining": 0.25}},
            {"id": "gain_ranges", "layer": "pad", "bpm": 100, "ranges": [{"start": 1, "end": 2.5}],
             "values": {"gain": 0.6, "depth_db": -9}},
            {"id": "gain_ranges", "layer": "pad", "bpm": 100, "ranges": [{"start": 1, "end": 2.5}],
             "points": [{"beat": 0, "value": 0.6}], "values": {"depth_db": -6}}
        ]),
    );
    m.insert(
        "suggest".into(),
        json!([{"layer": "pad", "from": 0, "at": 16, "range": [48, 72]}]),
    );
    m.insert(
        "preview".into(),
        json!([{"layer": "keys", "start": 0, "end": 4, "loops": 1, "block_frames": 256, "join_ms": 5,
                "paced": false, "live": false, "edits": [{"frame": 0, "param": "gain", "value": 0.8}]}]),
    );
    m.insert(
        "audition".into(),
        json!([
            {"start": 0, "end": 8, "solo": ["keys", "bass"], "mute": []},
            {"start": 0, "end": 4, "compare": ["@current", "a"], "match": true, "gap_seconds": 0.5},
            {"start": 0, "end": 4, "compare": ["a", "@current"], "aligned": true, "match": false}
        ]),
    );
    m.insert(
        "fit".into(),
        json!([{"seconds": 30, "markers": [{"id": "a", "at": 4.2}, {"id": "b", "at": 9.5, "land": "grid"}],
                "tolerance_ms": 10, "subdivision": 2, "beats_per_bar": 4, "land": "grid",
                "bpm_min": 60, "bpm_max": 180, "bpm_step": 1, "count": 5}]),
    );
    m.insert(
        "fit_file".into(),
        json!([{"seconds": 19.2, "markers": [{"id": "top", "at": 0, "land": "note"}], "tolerance_ms": 10,
                "subdivision": 1, "beats_per_bar": 4, "land": "grid", "fade_seconds": 1,
                "target_lufs": -24, "ceiling_dbfs": -1, "ceiling_dbtp": -1, "limiter": false},
                {"seconds": 2, "gain": 0.5},
                {"seconds": 2, "loudest": true}]),
    );
    m.insert(
        "deliver".into(),
        json!([{"seconds": 19.2, "markers": [{"id": "top", "at": 0}], "tolerance_ms": 10, "subdivision": 1,
                "beats_per_bar": 4, "land": "grid", "fade_seconds": 1, "target_lufs": -30, "ceiling_dbfs": -1,
                "ceiling_dbtp": -1, "limiter": true, "overwrite": false},
                {"seconds": 2, "gain": 0.5},
                {"seconds": 2, "target_lufs": -14, "loudest": true}]),
    );
    m.insert(
        "cues".into(),
        json!([{"beats_per_bar":3},{"beats_per_bar":4,"export":{"seek_frame":0,"offset_frames":100}}]),
    );
    m.insert(
        "take_mix".into(),
        json!([{"base": "@current", "layers": {"keys": "a"}}]),
    );
    m
}

/// A project that uses every field of the format at least once.
fn project() -> Value {
    json!({
        "version": 1, "saved_by": "0.7.7", "title": "Every field", "bpm": 96, "beats": 32, "seed": 7,
        "video": {"path": "video/clip.mp4", "offset_ms": 250},
        "tempo_map": [{"beat": 0, "bpm": 96, "curve": "ramp"},
                      {"beat": 4, "bpm": 120}, {"beat": 8, "bpm": 96, "curve": "step"}],
        "layers": [
            {"id": "pad", "voice": "pad", "gain": 0.66, "pan": -0.1, "width": 1.2, "bass_mono_hz": 180,
             "tone": 0.43, "space": 0.51, "mute": false,
             "duck": {"layer": "kick", "drop_db": 6, "attack_ms": 5, "release_ms": 180},
             "notes": [{"beat": 0, "len": 8, "key": 60, "vel": 70}],
             "automation": [{"beat": 0, "value": 0.4}, {"beat": 8, "value": 0.6}]},
            {"id": "keys", "voice": "velvet", "gain": 0.35, "pan": 0.1, "tone": 0.37, "space": 0.21, "mute": false,
             "synth": {"lfo_hz": 0.12, "lfo_depth": 0.34, "lfo_target": "filter", "lfo_wave": "sine",
                       "detune_cents": 8, "drive": 0.55, "attack_ms": 115, "release_ms": 650,
                       "thickness": 0.72, "pwm": 0.55},
             "performance": {"stable": true, "legato": true, "glide_ms": 40, "decay_ms": 300, "sustain": 0.8,
                             "filter_attack_ms": 12, "filter_decay_ms": 320, "filter_sustain": 0.2,
                             "filter_release_ms": 220, "filter_octaves": 1, "drift": 0.5, "scoop": 0.5,
                             "stack": 0.8, "gear_num": 7, "gear_den": 3, "gear_phase": 0.125, "gear_mix": 0.4},
             "lanes": [{"param": "cutoff_hz", "points": [{"beat": 0, "value": 800, "curve": "smooth"},
                                                        {"beat": 8, "value": 2000}]}],
             "gestures": [{"id": "swell",
                           "points": [{"beat": 0, "value": 0, "curve": "bezier", "c1": 0.2, "c2": 0.8},
                                      {"beat": 8, "value": 1}],
                           "links": [{"param": "tone", "from": 0.3, "to": 0.6}]}],
             "notes": [{"beat": 0, "len": 4, "key": 64, "vel": 80}, {"beat": 4, "len": 4, "key": 67, "vel": 80}],
             "automation": []},
            {"id": "drums", "voice": "group", "gain": 1, "pan": 0, "tone": 0.5, "space": 0, "mute": false,
             "lanes": [{"param": "comp_mix", "points": [{"beat": 0, "value": 0.6}]}],
             "notes": [], "automation": []},
            {"id": "kick", "voice": "thump", "group": "drums", "gain": 0.79, "pan": 0, "tone": 0.39, "space": 0, "mute": false,
             "drum": {"noise": 0.025, "strike": 0.6, "damping": 0.54, "decay_ms": 340, "tune_semitones": 0,
                      "body": 0.9},
             "notes": [{"beat": 0, "len": 0.5, "key": 36, "vel": 100}], "automation": []}
        ],
        "memory": {
            "sections": [{"id": "intro", "start": 0, "end": 8}],
            "motifs": [{"id": "riff", "beats": 4, "notes": [{"beat": 0, "len": 1, "key": 64, "vel": 80}]}],
            "locks": [{"id": "keep", "kind": "time", "layer": "keys", "start": 0, "end": 8}],
            "preferences": {"references": ["Night Study"], "prefer": ["warm"], "avoid": ["harsh"]}
        }
    })
}

/// Every op, in an order where each is valid after the ones before it, on
/// the project the first `new` example writes.
fn edit_batch() -> Value {
    let mut ops = vec![
        json!({"op": "add_layer", "id": "drums", "voice": "thump"}),
        json!({"op": "add_layer", "id": "keys", "voice": "velvet", "gain": 0.3, "pan": 0.1, "tone": 0.4, "space": 0.2}),
        json!({"op": "duck", "layer": "bass", "settings": {
            "layer": "drums", "drop_db": 6, "attack_ms": 5, "release_ms": 180}}),
        json!({"op": "clear_duck", "layer": "bass"}),
        json!({"op": "add_layer", "id": "bus", "voice": "group"}),
        json!({"op": "group", "layers": ["drums", "bass"], "group": "bus"}),
        json!({"op": "clear_group", "layers": ["drums", "bass"]}),
        json!({"op": "remove_layer", "layer": "bus"}),
        json!({"op":"resonators","layer":"drums","modes":[{"frequency_hz":440,"amplitude":0.4,"decay_ms":700}],"resonator_key":36}),
        json!({"op":"clear_resonators","layer":"drums"}),
        json!({"op":"continuous","layer":"keys","settings":{"color":"pink","seed":7}}),
        json!({"op":"clear_continuous","layer":"keys"}),
        // Exercise clip metadata transiently; never save placeholder hashes.
        json!({"op": "add_layer", "id": "audio_demo", "voice": "audio"}),
        json!({"op":"voice_processing","layer":"audio_demo","settings":{"de_ess_db":-24,"ceiling_dbtp":-1}}),
        json!({"op":"clear_voice_processing","layer":"audio_demo"}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "add", "clip": {
            "source": "a".repeat(64), "converted": "b".repeat(64), "beat": 0, "to": 2}}}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "move", "index": 0, "start": 1}}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "trim", "index": 0, "from": 0.25, "to": 1.75}}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "set", "index": 0,
            "gain": 0.8, "speed": 0.75, "reverse": true, "fade_in": 0.1, "fade_out": 0.1}}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "split", "index": 0, "at": 2}}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "repeat", "index": 1, "count": 2}}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "remove", "index": 0}}),
        json!({"op": "clip", "layer": "audio_demo", "change": {"action": "set", "index": 0,
            "speed": 0.75, "pitch": 3, "stretch": 1.25, "formant_preservation": 0.8,
            "speed_curve": [{"at": 0, "value": 0.75}, {"at": 1, "value": 1}],
            "pitch_curve": [{"at": 0, "value": 3}, {"at": 0.5, "value": 7}, {"at": 1, "value": 0}],
            "stretch_curve": [{"at": 0, "value": 1.25}, {"at": 1, "value": 1}]}}),
        json!({"op": "chop", "chop": {"layer": "audio_demo", "source": "c".repeat(64), "converted": "d".repeat(64),
               "to": 3.4, "bpm": 140, "bar": 16, "pattern": ["0/4 4/4r 8/2*4^ 10/2 12/4t"]}}),
        json!({"op": "remove_layer", "layer": "audio_demo"}),
    ];
    let set = |layer: &str, param: &str, value: Value| json!({"op": "set", "layer": layer, "param": param, "value": value});
    for (param, value) in [
        ("gain", json!(0.6)),
        ("pan", json!(0.1)),
        ("width", json!(1.1)),
        ("bass_mono_hz", json!(180)),
        ("tone", json!(0.45)),
        ("space", json!(0.5)),
        ("mute", json!(false)),
        ("voice", json!("pad")),
    ] {
        ops.push(set("pad", param, value));
    }
    for (param, value) in [
        ("lfo_hz", json!(0.2)),
        ("lfo_depth", json!(0.3)),
        ("lfo_target", json!("pitch")),
        ("lfo_wave", json!("triangle")),
        ("detune_cents", json!(6)),
        ("drive", json!(0.5)),
        ("attack_ms", json!(40)),
        ("release_ms", json!(600)),
        ("thickness", json!(0.7)),
        ("pwm", json!(0.5)),
        ("cutoff_hz", json!(1200)),
        ("resonance", json!(0.6)),
        ("filter_mode", json!("band")),
        ("osc_wave", json!("pulse")),
        ("pulse_width", json!(0.25)),
        ("lfo2_hz", json!(3)),
        ("lfo2_depth", json!(0.4)),
        ("lfo2_wave", json!("smooth_random")),
        ("lfo2_target", json!("level")),
    ] {
        ops.push(set("keys", param, value));
    }
    for (param, value) in [
        ("noise", json!(0.03)),
        ("strike", json!(0.6)),
        ("damping", json!(0.5)),
        ("decay_ms", json!(300)),
        ("tune_semitones", json!(-2)),
        ("body", json!(0.9)),
        ("sweep_semitones", json!(12)),
        ("sweep_ms", json!(20)),
    ] {
        ops.push(set("drums", param, value));
    }
    ops.extend([
        json!({"op": "set", "layer": "pad", "param": "gain_db", "by": 3}),
        json!({"op": "set", "layer": "pad", "param": "tone", "by": -0.05}),
        json!({"op": "set", "layer": "pad", "values": {
            "pan": -0.1, "space": 0.3, "tone": {"by": 0.1}}}),
        json!({"op": "set", "layer": "keys", "param": "room_send", "value": 0.4}),
        json!({"op": "insert", "layer": "keys", "note": {"beat": 0, "len": 4, "key": 60, "vel": 80}}),
        json!({"op": "notes", "layer": "keys", "rows": [
            [5, 1, 64, 70], [6, 1, [67, 71, 74], 75]]}),
        json!({"op": "notes", "layer": "keys", "cut": true, "rows": [[6.5, 1, 67, 70]]}),
        json!({"op": "insert", "layer": "bass", "note": {"beat": 0, "len": 1.5, "key": 36, "vel": 90}}),
        json!({"op": "modify", "layer": "bass", "index": 0, "note": {"beat": 0, "len": 1.75, "key": 36, "vel": 96}}),
        json!({"op": "insert", "layer": "bass", "note": {"beat": 2, "len": 1.5, "key": 43, "vel": 80}}),
        json!({"op": "insert", "layer": "bass", "note": {"beat": 6, "len": 1, "key": 31, "vel": 70}}),
        json!({"op": "remove", "layer": "bass", "index": 2}),
        json!({"op": "automation", "layer": "pad", "points": [{"beat": 0, "value": 0.3}, {"beat": 16, "value": 0.7}]}),
        json!({"op": "lane", "layer": "keys", "lane": {"param": "cutoff_hz",
               "points": [{"beat": 0, "value": 800, "curve": "smooth"}, {"beat": 16, "value": 2400}]}}),
        json!({"op": "remove_lane", "layer": "keys", "param": "cutoff_hz"}),
        json!({"op": "effects", "layer": "keys", "off": ["space"], "on": ["delay"], "remove": ["room"]}),
        json!({"op": "lane", "layer": "keys", "lane": {"param": "delay_sync_beats", "points": [{"beat": 0, "value": 0.75}]}}),
        json!({"op": "lane", "layer": "keys", "lane": {"param": "ping_pong", "points": [{"beat": 0, "value": 1}]}}),
        json!({"op": "lane", "layer": "keys", "lane": {"param": "crush", "points": [{"beat": 0, "value": 0.3}]}}),
        json!({"op": "lane", "layer": "keys", "lane": {"param": "low_pass_hz",
               "points": [{"beat": 0, "value": 400}, {"beat": 16, "value": 20000}]}}),
        json!({"op": "gesture", "layer": "keys", "gesture": {"id": "swell",
               "points": [{"beat": 0, "value": 0, "curve": "bezier", "c1": 0.2, "c2": 0.8}, {"beat": 8, "value": 1}],
               "links": [{"param": "tone", "from": 0.3, "to": 0.6}]}}),
        json!({"op": "remove_gesture", "layer": "keys", "id": "swell"}),
        json!({"op": "performance", "layer": "keys", "performance": {"stable": true, "legato": true,
               "glide_ms": 40, "decay_ms": 300, "sustain": 0.8, "filter_attack_ms": 12, "filter_decay_ms": 320,
               "filter_sustain": 0.2, "filter_release_ms": 220, "filter_octaves": 1, "drift": 0.5,
               "scoop": 0.5, "stack": 0.8, "gear_num": 7, "gear_den": 3, "gear_phase": 0.125, "gear_mix": 0.4}}),
        json!({"op": "performance", "layer": "keys", "performance": {"decay_ms": 1500, "sustain": 0,
               "mod_attack_ms": 1, "mod_decay_ms": 300, "mod_fm_index": 2, "mod_filter": 0.5,
               "vel_mod_amount": 0.5, "noise_level": 0.2, "noise_attack_ms": 1, "noise_decay_ms": 40}}),
        json!({"op": "effects", "layer": "keys", "on": ["space"]}),
        json!({"op": "clear_performance", "layer": "keys"}),
        json!({"op": "pattern", "pattern": {"layer": "pad", "start": 0, "end": 32, "step": 16,
               "chord": [50, 57, 62], "gate": 1, "vel": 60}}),
        json!({"op": "pattern", "pattern": {"layer": "lead", "start": 0, "end": 8, "step": 0.5,
               "chord": [60, 64, 67], "order": "up", "octaves": 2, "range": [48, 84], "rhythm": "Xx.x",
               "gate": 0.5, "vel": 70, "accent": 90, "vary": 3, "omit": 0.1, "seed": 5}}),
        json!({"op": "pattern", "pattern": {"layer": "lead", "start": 8, "end": 16, "step": 0.25, "key": 72,
               "octave": -1, "phase": "continue", "rhythm": "x.x.", "euclid": [3, 8], "rotate": 2,
               "order": [0]}}),
        json!({"op": "pattern", "pattern": {"layer": "drums", "start": 0, "end": 32, "step": 1, "key": 36,
               "rhythm": "Xxxx", "vel": 90, "accent": 110}}),
        json!({"op": "pattern", "pattern": {"layer": "bass", "start": 8, "end": 16, "step": 2, "held": "pad",
               "gate": 0.75, "vel": 85}}),
        json!({"op": "velocity", "layer": "bass", "start": 0, "end": 4, "delta": -6}),
        json!({"op": "velocity", "layer": "bass", "start": 0, "end": 4, "delta": -12, "delta_to": 6}),
        json!({"op": "groove", "layer": "bass", "start": 0, "end": 16, "swing": 0.62, "step": 0.5,
               "late_ms": 9, "spread_ms": 4, "seed": 3}),
        json!({"op": "tempo", "bpm": 100, "tempo_map": [
            {"beat": 0, "bpm": 100, "curve": "ramp"},
            {"beat": 4, "bpm": 120}, {"beat": 8, "bpm": 100, "curve": "step"}]}),
        json!({"op": "tempo", "bpm": 100}),
        json!({"op": "video", "path": "media/Scene 01.mov", "offset_ms": -500}),
        json!({"op": "clear_video"}),
        json!({"op": "length", "beats": 32}),
        json!({"op": "section", "section": {"id": "intro", "start": 0, "end": 8}}),
        json!({"op": "section", "section": {"id": "verse", "start": 8, "end": 24}}),
        json!({"op": "remove_section", "id": "intro"}),
        json!({"op": "capture", "id": "riff", "layer": "bass", "start": 0, "end": 4}),
        json!({"op": "replay", "id": "riff", "layer": "bass", "start": 24, "transpose": 2,
               "velocity_delta": -4, "omit": [1], "replace": false}),
        json!({"op": "remove_motif", "id": "riff"}),
        json!({"op": "lock", "lock": {"id": "keep", "kind": "time", "layer": "bass", "start": 0, "end": 4}}),
        json!({"op": "unlock", "id": "keep"}),
        json!({"op": "preferences", "preferences": {"references": ["Night Study"], "prefer": ["warm"],
               "avoid": ["harsh"]}}),
        json!({"op": "reset_preferences"}),
        json!({"op": "remove_layer", "layer": "drums"}),
    ]);
    Value::Array(ops)
}
