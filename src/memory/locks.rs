use super::{overlaps, window};
use crate::model::{Layer, Note, Project, present};
use serde::{Deserialize, Serialize};

/// The wire names of `Kind`, for `schema`.
pub(crate) const KINDS: [&str; 4] = ["layer", "notes", "time", "harmony"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
pub enum Kind {
    Layer,
    Notes,
    Time,
    Harmony,
}

impl TryFrom<String> for Kind {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "layer" => Ok(Self::Layer),
            "notes" => Ok(Self::Notes),
            "time" => Ok(Self::Time),
            "harmony" => Ok(Self::Harmony),
            _ => Err("expected layer, notes, time or harmony lock"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub id: String,
    pub kind: Kind,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub layer: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub start: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub end: Option<f64>,
}

impl Lock {
    pub(super) fn validate(&self, project: &Project) -> Result<(), String> {
        if let Some(id) = &self.layer {
            if !project.layers.iter().any(|l| l.id == *id) {
                return Err(format!(
                    "layer: unknown lock layer: {}; the layers are {}",
                    crate::model::clip(id),
                    crate::edit::layer_ids(project)
                ));
            }
        } else if self.kind != Kind::Time {
            return Err("only time locks may omit layer".into());
        }
        match (self.start, self.end) {
            (None, None) if self.kind != Kind::Time => Ok(()),
            (Some(start), Some(end)) if self.kind != Kind::Layer => {
                window(start, end, project.beats)
            }
            _ => {
                Err("supply start and end together; required for time, forbidden for layer".into())
            }
        }
    }

    fn protected<'a>(&'a self, layer: &'a Layer) -> impl Iterator<Item = Note> + 'a {
        layer.notes.iter().copied().filter_map(|mut n| {
            if let (Some(start), Some(end)) = (self.start, self.end)
                && !overlaps(&n, start, end)
            {
                return None;
            }
            if self.kind == Kind::Harmony {
                n.vel = 0;
            }
            Some(n)
        })
    }

    fn allows(&self, a: &Layer, b: &Layer) -> bool {
        if a == b {
            return true;
        }
        match self.kind {
            Kind::Layer => return false,
            Kind::Time => {
                // Curves and patch settings can affect a window even when all
                // their points are outside it. Compare every non-note field.
                let mut settings = a.clone();
                settings.notes.clone_from(&b.notes);
                if settings != *b {
                    return false;
                }
            }
            Kind::Harmony => {
                if a.voice != b.voice
                    || a.performance.unwrap_or_default().legato
                        != b.performance.unwrap_or_default().legato
                {
                    return false;
                }
            }
            Kind::Notes => {}
        }
        // Compare both selections, including additions to empty windows.
        self.protected(a).eq(self.protected(b))
    }
}

/// What to do about a lock that refuses a change.
pub(crate) fn remedy(id: &str) -> String {
    format!(
        "to change it anyway, unlock {id} first, which can be an earlier op of the same batch \
         ({{\"op\":\"unlock\",\"id\":\"{id}\"}}), and lock again afterwards if it should stay protected"
    )
}

/// Compare *each* transition against its input locks, not the final batch
/// state. The sole authorized removal is an explicit unlock by matching ID.
pub(crate) fn check_locks(
    before: &Project,
    after: &Project,
    unlock: Option<&str>,
) -> Result<(), String> {
    let Some(memory) = &before.memory else {
        return Ok(());
    };
    for lock in &memory.locks {
        let retained = after
            .memory
            .as_ref()
            .is_some_and(|m| m.locks.contains(lock));
        if !retained && unlock != Some(&lock.id) {
            return Err(format!("explicit unlock required: {}", lock.id));
        }
        if before.bpm != after.bpm
            || before.tempo_map != after.tempo_map
            || before.beats != after.beats
            || before.seed != after.seed
        {
            return Err(format!(
                "lock {} protects tempo, length and seed; {}",
                lock.id,
                remedy(&lock.id)
            ));
        }
        if before.layers.len() != after.layers.len() {
            return Err(format!(
                "lock {} requires the same layers; {}",
                lock.id,
                remedy(&lock.id)
            ));
        }
        for (a, b) in before.layers.iter().zip(&after.layers) {
            if a.id != b.id
                || (lock.layer.as_ref().is_none_or(|id| id == &a.id) && !lock.allows(a, b))
            {
                return Err(format!(
                    "lock {} protects layer {}; {}",
                    lock.id,
                    a.id,
                    remedy(&lock.id)
                ));
            }
        }
    }
    Ok(())
}
