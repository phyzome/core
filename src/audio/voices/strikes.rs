//! The notes of a layer whose voice needs no [`super::Scheduler`], struck and
//! rung out frame by frame.
use super::{Cursor, Layer, Stereo, classic, kit, variation};
use crate::model::Drum;

#[derive(Clone)]
struct Event {
    at: usize,
    gate: usize,
    index: usize,
}

// Not boxed: a strike must not allocate.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
enum Voice {
    Classic(classic::Voice),
    Kit(kit::Voice),
}

#[derive(Clone)]
struct Playing {
    index: usize,
    start: usize,
    stop: usize,
    voice: Voice,
}

#[derive(Clone)]
pub(in crate::audio) struct Strikes {
    seed: u64,
    stable: bool,
    drum: Option<Drum>,
    events: std::iter::Peekable<std::vec::IntoIter<Event>>,
    active: Vec<Playing>,
}

impl Strikes {
    pub(in crate::audio) fn new(layer: &Layer, beat: f64, seed: u64) -> Self {
        let frame = |beats: f64| (beats * beat).round() as usize;
        let mut events: Vec<_> = layer
            .notes
            .iter()
            .enumerate()
            .map(|(index, n)| Event {
                at: frame(n.beat),
                gate: frame(n.beat + n.len) - frame(n.beat),
                index,
            })
            .collect();
        events.sort_by_key(|e| e.at);
        Self {
            seed,
            stable: layer.performance.is_some_and(|p| p.stable),
            drum: matches!(layer.voice.as_str(), "thump" | "rim" | "tick")
                .then(|| kit::patch(layer)),
            events: events.into_iter().peekable(),
            active: Vec::with_capacity(layer.notes.len()),
        }
    }

    /// Takes the drum the layer has now, for the hits to come.
    pub(in crate::audio) fn follow(&mut self, layer: &Layer) {
        self.drum = self.drum.map(|_| kit::patch(layer));
    }

    pub(in crate::audio) fn reserve(&mut self, notes: usize) {
        self.active.reserve(notes.saturating_sub(self.active.len()));
    }

    /// Adds the next frame. Allocates nothing.
    pub(in crate::audio) fn tick(
        &mut self,
        frame: &mut Stereo,
        now: usize,
        cc: f32,
        layer: &Layer,
        cursor: &Cursor,
    ) {
        while let Some(event) = self.events.next_if(|e| e.at == now) {
            let note = &layer.notes[event.index];
            let seed = variation(self.seed, note, now, self.stable);
            let (voice, length) = if let Some(base) = self.drum {
                let drum = kit::struck(base, cursor);
                let voice = kit::Voice::new(layer, note, event.gate, seed, drum);
                let stop = voice.stop();
                (Voice::Kit(voice), stop)
            } else {
                let voice = classic::Voice::new(&layer.voice, note, event.gate, seed);
                let stop = voice.stop;
                (Voice::Classic(voice), stop)
            };
            // The renderer sums a layer in the order its notes are written.
            let place = self.active.partition_point(|v| v.index < event.index);
            self.active.insert(
                place,
                Playing {
                    index: event.index,
                    start: now,
                    stop: now + length,
                    voice,
                },
            );
        }
        let tone = layer.tone as f32;
        self.active.retain_mut(|v| {
            if now < v.stop {
                match &mut v.voice {
                    Voice::Classic(voice) => voice.tick(frame, now - v.start, cc, tone),
                    Voice::Kit(voice) => voice.tick(frame, now - v.start, cc, tone),
                }
            }
            now + 1 < v.stop
        });
    }
}
