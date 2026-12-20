//! A client owns the immutable WAV, a monotonic clock and one continuation.
//! Core owns the timeline math and checks the project generation on every step.
mod clock;

use crate::store;
use clock::{Action, Clock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const RATE: u64 = 48_000;
const STALE: &str = "stale transport: prepare a new render";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    revision: String,
    cursor: String,
    render_id: String,
    total: u64,
    clock: Clock,
}

impl Session {
    // Corruption detection, not authentication. Tokens never grant file access.
    fn reply(&self) -> Result<Value, String> {
        let body = serde_json::to_string(self).map_err(|e| e.to_string())?;
        let token = format!("v1:{}:{body}", blake3::hash(body.as_bytes()));
        let frame = self.clock.frame();
        Ok(json!({
            "transport_version":1, "revision":self.revision, "cursor":self.cursor,
            "render_id":self.render_id, "sample_rate":RATE, "token":token,
            "playing":self.clock.playing(), "elapsed_frames":frame, "total_frames":self.total,
            "elapsed_seconds":frame as f64 / RATE as f64, "total_seconds":self.total as f64 / RATE as f64
        }))
    }

    fn decode(token: &str) -> Result<Self, String> {
        let bad = "invalid transport token";
        if token.len() > 1024 {
            return Err(bad.into());
        }
        let (sum, body) = token
            .strip_prefix("v1:")
            .and_then(|s| s.split_once(':'))
            .ok_or(bad)?;
        if blake3::hash(body.as_bytes()).to_hex().as_str() != sum {
            return Err(bad.into());
        }
        let session: Self = serde_json::from_str(body).map_err(|_| bad)?;
        if session.total == 0
            || session.total > (crate::model::MAX_SCORE_SECONDS as u64 + 4) * RATE
            || blake3::Hash::from_hex(&session.render_id).is_err()
            || session.render_id.bytes().any(|b| b.is_ascii_uppercase())
        {
            return Err(bad.into());
        }
        Ok(session)
    }
}

// Bind the completed mix to a watch snapshot before publishing the WAV.
pub(crate) fn start(
    file: &Path,
    source: &[u8],
    wav: &[u8],
    frames: usize,
) -> Result<Value, String> {
    let feed = store::watch(file, None)?;
    let revision = store::revision(source);
    if feed["revision"] != revision {
        return Err(STALE.into());
    }
    Session {
        revision,
        cursor: feed["cursor"]
            .as_str()
            .ok_or("missing watch cursor")?
            .into(),
        render_id: blake3::hash(wav).to_hex().to_string(),
        total: frames as u64,
        clock: Clock::default(),
    }
    .reply()
}

fn unsigned(text: &str) -> Result<u64, String> {
    if text.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = text.parse()
    {
        return Ok(n);
    }
    Err("expected unsigned decimal integer (u64)".into())
}

pub(crate) fn advance(
    file: &Path,
    op: &str,
    id: &str,
    token: &str,
    tick: &str,
    rest: &[String],
) -> Result<Value, String> {
    let action = match (op, rest) {
        ("play", []) => Action::Play,
        ("pause", []) => Action::Pause,
        ("position", []) => Action::Position,
        ("seek", [frame]) => Action::Seek(unsigned(frame)?),
        _ => {
            return Err("expected play, pause, position or seek (only seek requires FRAME)".into());
        }
    };
    let mut session = Session::decode(token)?;
    if id != session.render_id {
        return Err("transport render_id mismatch".into());
    }
    session
        .clock
        .apply(action, unsigned(tick)?, session.total)?;
    let feed = store::watch(file, None)?;
    if feed["revision"] != session.revision || feed["cursor"] != session.cursor {
        return Err(STALE.into());
    }
    session.reply()
}

pub(crate) fn catalog() -> Value {
    json!({
        "transport_version":1,"schema":"schema.outputs.transport","sample_rate":RATE,
        "prepare":"transport FILE prepare OUT.wav: full cached-stem mix including tail, paused at frame 0",
        "usage":"transport FILE play|pause|position|seek RENDER_ID TOKEN TICK_US [FRAME]",
        "render_id":"BLAKE3 of complete WAV; retain immutable bytes and pass the latest token",
        "tick_us":"nondecreasing u64 client monotonic microseconds; floor to frames, error <1 frame",
        "seek":"absolute integer FRAME in 0..=total_frames; EOF stops playback",
        "invalidation":"revision or watch cursor change requires prepare, even after undo",
        "device":false
    })
}
