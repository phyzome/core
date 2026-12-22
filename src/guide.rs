//! The skill and the guidance topics, compiled into the binary so the
//! instructions always describe the binary that prints them.
//!
//! Every file here is Markdown written to one discipline, which
//! `tests/guide.rs` enforces on every build: commands, ops, voices, controls,
//! fields, recipe ids, schema names and topic names are code spans that must
//! exist in the binary; a starting range for a control is a code span of the
//! form `voice: control LOW–HIGH` (or `control LOW–HIGH`, or one value) inside
//! that control's limits; and every example command runs.
use serde_json::{Value, json};

/// What `phyzome skill` prints, byte for byte.
/// `phyzome licences`: PHYZOME's two licences and the notices of every
/// package built into the binary, as the repository holds them
/// (THIRD-PARTY-LICENSES is written by scripts/licences.py from Cargo.lock).
pub(crate) const LICENCES: &str = concat!(
    "# PHYZOME licences\n\n",
    "PHYZOME is licensed under the MIT license or the Apache License, Version 2.0, at your option. ",
    "Both texts follow, then the licences and notices of the Rust packages built into this binary.\n\n",
    "## LICENSE-MIT\n\n```text\n",
    include_str!("../LICENSE-MIT"),
    "```\n\n## LICENSE-APACHE\n\n```text\n",
    include_str!("../LICENSE-APACHE"),
    "```\n\n## THIRD-PARTY-LICENSES\n\n```text\n",
    include_str!("../THIRD-PARTY-LICENSES"),
    "```\n",
);

pub(crate) const SKILL: &str = include_str!("guide/skill.md");

/// Topic name and text. The first line after the heading is the summary
/// that `guide` lists.
const TOPICS: &[(&str, &str)] = &[
    ("audio", include_str!("guide/audio.md")),
    ("slices", include_str!("guide/slices.md")),
    ("chop", include_str!("guide/chop.md")),
    ("pitch", include_str!("guide/pitch.md")),
    ("metal", include_str!("guide/metal.md")),
    ("stretch", include_str!("guide/stretch.md")),
    ("voices", include_str!("guide/voices.md")),
    ("words", include_str!("guide/words.md")),
    ("synths", include_str!("guide/synths.md")),
    ("filter", include_str!("guide/filter.md")),
    ("modulation", include_str!("guide/modulation.md")),
    ("wobble", include_str!("guide/wobble.md")),
    ("bass", include_str!("guide/bass.md")),
    ("drums", include_str!("guide/drums.md")),
    ("mixing", include_str!("guide/mixing.md")),
    ("groups", include_str!("guide/groups.md")),
    ("switches", include_str!("guide/switches.md")),
    ("space", include_str!("guide/space.md")),
    ("motion", include_str!("guide/motion.md")),
    ("rhythm", include_str!("guide/rhythm.md")),
    ("harmony", include_str!("guide/harmony.md")),
    ("memory", include_str!("guide/memory.md")),
    ("recipes", include_str!("guide/recipes.md")),
    ("endings", include_str!("guide/endings.md")),
    ("loops", include_str!("guide/loops.md")),
    ("diagnose", include_str!("guide/diagnose.md")),
    ("measure", include_str!("guide/measure.md")),
    ("delivery", include_str!("guide/delivery.md")),
    ("takes", include_str!("guide/takes.md")),
    ("cache", include_str!("guide/cache.md")),
    ("midi", include_str!("guide/midi.md")),
    ("errors", include_str!("guide/errors.md")),
    ("limits", include_str!("guide/limits.md")),
    ("contract", include_str!("../docs/contract.md")),
];

fn summary(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("")
}

pub(crate) fn names() -> Vec<&'static str> {
    TOPICS.iter().map(|(n, _)| *n).collect()
}

/// `guide`: the topics, one line each.
pub(crate) fn list() -> Value {
    let topics: Vec<Value> = TOPICS
        .iter()
        .map(|(name, text)| {
            json!({"topic": name, "summary": summary(text),
                   "words": text.split_whitespace().count()})
        })
        .collect();
    json!({"ok": true, "command": "guide", "topics": topics,
           "usage": "phyzome guide TOPIC prints one topic as Markdown; phyzome skill prints the working instructions"})
}

/// `guide TOPIC`: the topic's Markdown.
pub(crate) fn topic(name: &str) -> Result<&'static str, String> {
    TOPICS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, text)| *text)
        .ok_or_else(|| {
            format!(
                "unknown guide topic: {}; the topics are {}",
                crate::model::clip(name),
                names().join(", ")
            )
        })
}
