// The browser build (wasm32) uses only part of what the commands need.
#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]
pub mod audio;
mod chop;
#[cfg(not(target_arch = "wasm32"))]
pub mod cli;
pub mod control;
#[cfg(not(target_arch = "wasm32"))]
mod diagnose;
mod edit;
mod groove;
mod guide;
mod harmony;
mod harmony_plan;
mod loudness;
#[cfg_attr(target_arch = "wasm32", path = "web/media.rs")]
mod media;
pub mod memory;
pub mod midi;
pub mod model;
mod motion;
mod new;
mod pattern;
pub mod player;
#[cfg(not(target_arch = "wasm32"))]
mod probe;
mod recipes;
#[cfg(not(target_arch = "wasm32"))]
mod render;
mod resample;
mod schema;
mod score;
#[cfg(not(target_arch = "wasm32"))]
mod skill;
#[cfg(not(target_arch = "wasm32"))]
mod slice_candidates;
#[cfg(not(target_arch = "wasm32"))]
mod snap;
mod spectral;
#[cfg_attr(target_arch = "wasm32", path = "web/store.rs")]
mod store;
pub mod switches;
pub mod tempo;
#[cfg(test)]
mod testing;
mod timing;
#[cfg(not(target_arch = "wasm32"))]
mod transport;
pub mod video;
mod vocal_envelope;
mod vocal_pitch;
mod wav_in;
