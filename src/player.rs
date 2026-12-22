//! A score held in memory, for a host without a command line: read it, change
//! it with the edits `edit` takes (not `harmony`, which reads a project file,
//! and none that brings in a recording), and get the samples `render` writes.
use crate::{
    audio::{self, Stems},
    edit,
    model::Project,
    store, timing,
};

const RECORDINGS: &str = "this score uses recordings, which a player cannot open";

/// The most a browser player may need: well under the 4 GiB a wasm32 memory
/// can address, and above the 1 GB that 16 parts of two minutes take.
#[cfg(any(test, target_arch = "wasm32"))]
const MEMORY_BUDGET: u64 = 1536 << 20;

/// Whether `parts` kept parts of `frames` frames fit the budget. A part is
/// 8 bytes a frame. Beside them a render holds up to eight buffers of that
/// length: the mix (two), the part in hand, a duck's two keys, a group's sum,
/// the samples handed out, and the curves of the part being made.
#[cfg(any(test, target_arch = "wasm32"))]
fn fits(parts: usize, frames: usize) -> Result<(), String> {
    let needed = (parts as u64 + 8) * frames as u64 * 8;
    if needed <= MEMORY_BUDGET {
        return Ok(());
    }
    Err(format!(
        "this score is too big for a player: {parts} parts of {} s need about {} MB of memory and it may use {} MB; make it shorter, or use fewer parts",
        frames.div_ceil(48_000),
        needed.div_ceil(1_000_000),
        MEMORY_BUDGET / 1_000_000,
    ))
}

/// What a player cannot take, at `open` and after an edit.
fn check(project: &Project) -> Result<(), String> {
    if project.layers.iter().any(|l| !l.clips.is_empty()) {
        return Err(RECORDINGS.into());
    }
    // Only a browser has this little memory; groups and silent parts keep none.
    #[cfg(target_arch = "wasm32")]
    {
        let (beat, frames) = audio::grid(project);
        let kept = |l: &&crate::model::Layer| l.voice != "group" && !audio::silent(l, beat);
        fits(project.layers.iter().filter(kept).count(), frames)?;
    }
    Ok(())
}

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
        check(&project)?;
        Ok(Self {
            project,
            stems: Stems::off(),
        })
    }

    /// One edit or an array of edits: all of them, or an error and no change.
    pub fn edit(&mut self, edits: &str) -> Result<(), String> {
        let next = edit::apply(&self.project, edits)?;
        store::serialize(&next)?; // as `edit` would refuse to save it
        check(&next)?;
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
        // Let go of parts that were removed or muted before making new ones.
        #[cfg(target_arch = "wasm32")]
        self.stems
            .keep(&self.project.layers, audio::grid(&self.project).0);
        audio::mix(&self.project, &mut self.stems)
    }

    /// `mix.wav`, byte for byte as `render` writes it with this build.
    pub fn wav(&mut self) -> Result<Vec<u8>, String> {
        audio::mix_file(&self.mix()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn score() -> Vec<u8> {
        store::serialize(&crate::testing::ensemble()).unwrap()
    }

    #[test]
    fn open_refuses_recordings_and_text_that_is_no_score() {
        assert!(Player::open(&score()).is_ok());
        assert!(Player::open(b"[]").is_err());
        assert!(Player::open(&vec![b' '; store::PROJECT_LIMIT + 1]).is_err());
        let mut with: Value = serde_json::from_slice(&score()).unwrap();
        let hash = "0".repeat(64);
        with["layers"].as_array_mut().unwrap().push(
            json!({"id":"tape","voice":"audio","gain":1,"pan":0,"space":0,"tone":0.5,
                "mute":false,"notes":[],"automation":[],
                "clips":[{"source":hash,"converted":hash,"beat":0,"to":1}]}),
        );
        let error = Player::open(with.to_string().as_bytes()).err().unwrap();
        assert_eq!(error, RECORDINGS);
    }

    #[test]
    fn a_refused_edit_leaves_the_score() {
        let mut player = Player::open(&score()).unwrap();
        let before = player.score().unwrap();
        let hash = "0".repeat(64);
        let recording = json!([
            {"op":"add_layer","id":"tape","voice":"audio"},
            {"op":"clip","layer":"tape","change":{"action":"add",
                "clip":{"source":hash,"converted":hash,"beat":0,"to":1}}},
        ]);
        assert_eq!(player.edit(&recording.to_string()), Err(RECORDINGS.into()));
        assert_eq!(player.score().unwrap(), before);
        let unknown = json!([
            {"op":"add_layer","id":"more","voice":"pad"},
            {"op":"remove_layer","layer":"nobody"},
        ]);
        assert!(player.edit(&unknown.to_string()).is_err());
        assert_eq!(player.score().unwrap(), before);
        player
            .edit(r#"{"op":"add_layer","id":"more","voice":"pad"}"#)
            .unwrap();
        assert_ne!(player.score().unwrap(), before);
    }

    #[test]
    fn the_mix_is_render_s() {
        let project = store::parse(&score()).unwrap();
        let out = tempfile::tempdir().unwrap();
        audio::render(&project, out.path()).unwrap();
        let rendered = std::fs::read(out.path().join("mix.wav")).unwrap();
        let mut player = Player::open(&score()).unwrap();
        assert_eq!(player.wav().unwrap(), rendered);
    }

    #[test]
    fn cues_are_the_sheet_of_the_score() {
        let player = Player::open(&score()).unwrap();
        let sheet: Value = serde_json::from_str(&player.cues(4).unwrap()).unwrap();
        let project = store::parse(&score()).unwrap();
        assert_eq!(sheet, timing::sheet(&project, 4));
        assert!(player.cues(0).is_err());
        assert!(player.cues(timing::MAX_BEATS_PER_BAR + 1).is_err());
    }

    #[test]
    fn the_budget_takes_a_long_song_and_refuses_more_than_it_holds() {
        // Two minutes, 16 parts: the measured song, about 1 GB.
        fits(16, 5_753_379).unwrap();
        // The most parts of that length.
        fits(26, 5_753_379).unwrap();
        assert!(fits(27, 5_753_379).is_err());
        // The longest score, 364 s with its tail.
        fits(3, 364 * 48_000).unwrap();
        let error = fits(4, 364 * 48_000).unwrap_err();
        assert!(error.contains("4 parts of 364 s"), "{error}");
        assert!(error.contains("shorter, or use fewer parts"), "{error}");
    }
}
