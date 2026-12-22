//! The stem cache of the browser build: each layer's last synthesized audio,
//! kept in memory, so turning one instrument's control only synthesizes that
//! instrument. It returns exactly what `layer_audio` would.
use super::{Layer, Stereo, effects::Meters, layer_audio};
use std::io;

struct Entry {
    id: String,
    key: String,
    audio: Vec<Stereo>,
    meters: Meters,
}

pub(crate) struct Stems {
    entries: Vec<Entry>,
    /// Layers synthesized since the last `take_made`.
    made: usize,
}

impl Stems {
    pub(crate) fn off() -> Self {
        Self {
            entries: vec![],
            made: 0,
        }
    }

    /// The disk cache keeps free space for a print; this one has no disk.
    pub(super) fn leave_room(&mut self, _bytes: u64) {}

    pub(crate) fn take_made(&mut self) -> usize {
        std::mem::take(&mut self.made)
    }

    pub(super) fn layer_audio(
        &mut self,
        layer: &Layer,
        frames: usize,
        beat: f64,
        seed: u64,
        _pass: usize,
    ) -> io::Result<(Vec<Stereo>, Meters)> {
        // Everything `layer_audio` reads. `Debug` and not JSON, which omits
        // defaults. A player has no clips, so no samples are printed.
        let key = format!("{frames} {} {seed} {layer:?}", beat.to_bits());
        if let Some(e) = self.entries.iter().find(|e| e.key == key) {
            return Ok((e.audio.clone(), e.meters.clone()));
        }
        let (audio, meters) = layer_audio(layer, frames, beat, seed);
        self.made += 1;
        // The newest audio of a layer replaces its last.
        self.entries.retain(|e| e.id != layer.id);
        self.entries.push(Entry {
            id: layer.id.clone(),
            key,
            audio: audio.clone(),
            meters: meters.clone(),
        });
        Ok((audio, meters))
    }
}
