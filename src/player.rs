//! A score held in memory, for a host without a command line: read it, change
//! it with the same edits `edit` takes, and get the samples `render` writes.
use crate::{
    audio::{self, Stems},
    edit,
    model::Project,
    store, timing,
};

pub struct Player {
    project: Project,
    stems: Stems,
}

impl Player {
    /// A project's JSON, checked as every command checks it.
    pub fn open(score: &[u8]) -> Result<Self, String> {
        if score.len() > store::PROJECT_LIMIT {
            return Err("project exceeds 4 MiB".into());
        }
        let project = store::parse(score)?;
        if project.layers.iter().any(|l| !l.clips.is_empty()) {
            return Err("this score uses recordings, which a player cannot open".into());
        }
        Ok(Self {
            project,
            stems: Stems::off(),
        })
    }

    /// One edit or an array of edits: all of them, or an error and no change.
    pub fn edit(&mut self, edits: &str) -> Result<(), String> {
        let next = edit::apply(&self.project, edits)?;
        store::serialize(&next)?; // as `edit` would refuse to save it
        self.project = next;
        Ok(())
    }

    /// Layers synthesized since the last call, rather than kept from before.
    #[cfg(target_arch = "wasm32")]
    pub fn take_made(&mut self) -> usize {
        self.stems.take_made()
    }

    /// The score as `edit` would have saved it.
    pub fn score(&self) -> Result<Vec<u8>, String> {
        store::serialize(&self.project)
    }

    /// What `cues` prints: every note, beat and bar with the renderer's own
    /// frames, so a page can move with the sound.
    pub fn cues(&self, beats_per_bar: u32) -> Result<String, String> {
        if !(1..=timing::MAX_BEATS_PER_BAR).contains(&beats_per_bar) {
            return Err("beats_per_bar is out of range".into());
        }
        Ok(timing::sheet(&self.project, beats_per_bar).to_string())
    }

    /// The mix as whole signed 24-bit words, at 48 kHz.
    pub fn mix(&mut self) -> Result<Vec<[f64; 2]>, String> {
        audio::mix(&self.project, &mut self.stems)
    }

    /// `mix.wav`, byte for byte as `render` writes it with this build.
    pub fn wav(&mut self) -> Result<Vec<u8>, String> {
        audio::mix_file(&self.mix()?)
    }
}
