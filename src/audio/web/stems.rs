//! The stem cache of the browser build: each layer's last synthesized audio,
//! kept in memory, so turning one instrument's control only synthesizes that
//! instrument. It returns exactly what `layer_audio` would. A silent layer is
//! not kept.
use super::{Layer, Stereo, ahead::Ahead, effects::Meters, layer_audio, silent};
use std::{io, sync::Arc};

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

    /// Nothing is made ahead: the browser build has one thread.
    pub(super) fn missing<'a>(
        &mut self,
        _asked: impl Iterator<Item = &'a Layer>,
        _frames: usize,
        _beat: f64,
        _seed: u64,
    ) -> Vec<&'a Layer> {
        vec![]
    }

    pub(super) fn make_ahead(&mut self, _ahead: Option<Arc<Ahead>>) {}

    pub(crate) fn take_made(&mut self) -> usize {
        std::mem::take(&mut self.made)
    }

    /// Drop what is kept of layers that are no longer in `layers`, or silent.
    pub(crate) fn keep(&mut self, layers: &[Layer], beat: f64) {
        self.entries
            .retain(|e| layers.iter().any(|l| l.id == e.id && !silent(l, beat)));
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
        // The last audio of this layer goes before the next is made.
        self.entries.retain(|e| e.id != layer.id);
        let (audio, meters) = layer_audio(layer, frames, beat, seed);
        if silent(layer, beat) {
            return Ok((audio, meters));
        }
        self.made += 1;
        self.entries.push(Entry {
            id: layer.id.clone(),
            key,
            audio: audio.clone(),
            meters: meters.clone(),
        });
        Ok((audio, meters))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(stems: &Stems) -> Vec<&str> {
        stems.entries.iter().map(|e| e.id.as_str()).collect()
    }

    #[test]
    fn keeps_each_sounding_layer_once() {
        let project = crate::testing::ensemble();
        let (beat, frames) = super::super::grid(&project);
        let mut layer = project.layers[0].clone();
        let mut stems = Stems::off();
        let get = |stems: &mut Stems, layer: &Layer| {
            let got = stems.layer_audio(layer, frames, beat, 7, 1).unwrap().0;
            assert_eq!(got, layer_audio(layer, frames, beat, 7).0);
        };
        get(&mut stems, &layer);
        get(&mut stems, &layer);
        assert_eq!(stems.take_made(), 1);
        layer.tone = 0.9;
        get(&mut stems, &layer);
        assert_eq!(stems.take_made(), 1);
        assert_eq!(kept(&stems), [layer.id.as_str()]);
        layer.mute = true;
        get(&mut stems, &layer);
        assert_eq!(stems.take_made(), 0);
        assert!(kept(&stems).is_empty());
    }

    #[test]
    fn lets_go_of_layers_the_score_no_longer_sounds() {
        let project = crate::testing::ensemble();
        let (beat, frames) = super::super::grid(&project);
        let mut layers = project.layers[..3].to_vec();
        let mut stems = Stems::off();
        for layer in &layers {
            stems.layer_audio(layer, frames, beat, 7, 1).unwrap();
        }
        layers.remove(0);
        layers[0].mute = true;
        stems.keep(&layers, beat);
        assert_eq!(kept(&stems), [layers[1].id.as_str()]);
    }
}
