//! A layer that plays, is turned and is shifted allocates and frees nothing:
//! a lock or a wait inside an allocator is heard as a gap.
use phyzome::audio::live::{LayerVoice, Setting};
use phyzome::control::Param;
use phyzome::model::Project;
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    _ = CALLS.try_with(|c| c.set(c.get() + 1));
}

// Passes every call on to the system's allocator as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

fn calls(work: impl FnOnce()) -> usize {
    let before = CALLS.with(Cell::get);
    work();
    CALLS.with(Cell::get) - before
}

/// Every voice there is, in a group and out of it, one ducked by all of a kind.
fn project() -> Project {
    let voices = [
        "round", "poly", "velvet", "kick", "snare", "hat", "bass", "pad", "lead", "pluck", "thump",
        "rim", "tick",
    ];
    let mut layers: Vec<Value> = voices
        .iter()
        .enumerate()
        .map(|(i, voice)| {
            let notes: Vec<_> = (0..12)
                .map(|n| json!({"beat": f64::from(n) * 0.3, "len": 0.5, "key": 40 + n, "vel": 70}))
                .collect();
            let mut layer = json!({"id": voice, "voice": voice, "gain": 0.2, "pan": 0, "tone": 0.5,
                "space": 0, "mute": false, "notes": notes, "automation": [], "lanes": [
                    {"param": "delay_send", "points": [{"beat": 0, "value": 0.2}]},
                    {"param": "room_send", "points": [{"beat": 0, "value": 0.2}]},
                    {"param": "chorus_send", "points": [{"beat": 0, "value": 0.2}]},
                    {"param": "pan", "points": [{"beat": 0, "value": -0.5}, {"beat": 3, "value": 0.5}]}]});
            if i < 3 {
                layer["performance"] = json!({"legato": true, "glide_ms": 30, "lfo_restart": true});
            }
            if i % 2 == 0 {
                layer["group"] = "bus".into();
            }
            layer
        })
        .collect();
    let bus = json!({"id": "bus", "voice": "group", "gain": 0.5, "pan": 0, "tone": 0.5, "space": 0.1,
        "mute": false, "notes": [], "automation": []});
    layers.push(bus);
    layers[1]["duck"] = json!({"layer": "kick", "also": ["round", "thump"], "drop_db": 9,
        "attack_ms": 5, "release_ms": 90});
    layers[2]["duck"] = json!({"layer": "kick", "drop_db": 9, "attack_ms": 5, "release_ms": 90,
        "length_ms": 60});
    let score =
        json!({"version": 1, "title": "All", "bpm": 120, "beats": 4, "seed": 3, "layers": layers});
    serde_json::from_value(score).unwrap()
}

#[test]
fn playing_and_turning_allocate_nothing() {
    let project = project();
    // The counter counts.
    assert!(calls(|| drop(std::hint::black_box(vec![0u8; 64]))) >= 2);
    for id in ["bus", "poly", "kick", "bass", "lead", "rim"] {
        let Ok(mut voice) = LayerVoice::prepare(&project, id) else {
            continue; // inside the bus
        };
        let parts: Vec<usize> = (0..voice.parts().count()).collect();
        let settings: Vec<Setting> = Setting::all().collect();
        // A copy has no less room than the original.
        let mut copy = voice.clone();
        for player in [&mut voice, &mut copy] {
            let mut block = [[0.; 2]; 64];
            let mut n = 0;
            let made = calls(|| {
                while player.process(&mut block) > 0 {
                    // Every setting of every part, one after the other, up and down.
                    let part = parts[n % parts.len()];
                    let setting = settings[(n / parts.len()) % settings.len()];
                    let value = [0.3, 0.9, 40., 900.][n % 4];
                    player.set_in(part, setting, value);
                    player.shift_in(part, Param::Pan, value / 1000., false);
                    player.mute_in(part, n % 3 == 0);
                    assert!(player.parts().nth(part).is_some());
                    n += 1;
                }
            });
            assert_eq!(made, 0, "{id} allocated");
            assert!(n > settings.len() * parts.len(), "{id}: only {n} turns");
        }
    }
}
