use super::{Knob, LIMIT, MAX_EDITS, PCM, Prepared, RAMP, RATE, Request, Stereo, live};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    thread,
    time::{Duration, Instant},
};

fn seconds(frame: usize) -> f64 {
    frame as f64 / RATE as f64
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}

fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

struct Ramp {
    current: f32,
    from: f32,
    to: f32,
    remaining: usize,
}

impl Ramp {
    fn new(value: f32) -> Self {
        Self {
            current: value,
            from: value,
            to: value,
            remaining: 0,
        }
    }

    fn target(&mut self, value: f64) {
        self.from = self.current;
        self.to = value as f32;
        self.remaining = RAMP;
    }

    fn next(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current = if self.remaining == 0 {
                self.to
            } else {
                self.from + (self.to - self.from) * smooth(1. - self.remaining as f32 / RAMP as f32)
            };
        }
        self.current
    }
}

struct Applied {
    frame: usize,
    param: Knob,
    value: f64,
    received: Option<Instant>,
    accepted: Instant,
}

struct Panel {
    gain: Ramp,
    tone: Ramp,
    applied: Vec<Applied>,
}

impl Panel {
    fn apply(&mut self, frame: usize, param: Knob, value: f64, received: Option<Instant>) {
        match param {
            Knob::Gain => self.gain.target(value),
            Knob::ToneOffset => self.tone.target(value),
        }
        self.applied.push(Applied {
            frame,
            param,
            value,
            received,
            accepted: Instant::now(),
        });
    }
}

struct Block {
    first: usize,
    end: usize,
    begin: Instant,
    done: Instant,
}

fn timing(epoch: Instant, elapsed: Duration, blocks: &[Block], req: &Request) -> Value {
    let mut processing = Vec::with_capacity(blocks.len());
    let mut busy = 0.;
    let mut processing_misses = 0;
    let mut wall_misses = 0;
    let mut wake_delay = 0_f64;
    let mut slack = f64::INFINITY;
    let mut wall_margin = f64::INFINITY;
    let mut max_load = 0_f64;
    for b in blocks {
        let work = ms(b.done - b.begin);
        let budget = seconds(b.end - b.first) * 1000.;
        let margin = seconds(b.end) * 1000. - ms(b.done - epoch);
        processing.push(work);
        busy += work;
        max_load = max_load.max(work / budget);
        processing_misses += usize::from(work > budget);
        wall_misses += usize::from(margin < 0.);
        wake_delay = wake_delay.max(ms(b.begin - epoch) - seconds(b.first) * 1000.);
        slack = slack.min(margin);
        wall_margin = wall_margin.min(margin / budget);
    }
    processing.sort_by(f64::total_cmp);
    let n = blocks.len();
    let duration = seconds(blocks[n - 1].end) * 1000.;
    json!({
        "blocks":n, "period_ms":seconds(req.block_frames)*1000., "elapsed_ms":ms(elapsed),
        "last_block_frames":blocks[n-1].end - blocks[n-1].first,
        "processing_ms":busy, "processing_mean_ms":busy/n as f64,
        "processing_p99_ms":processing[(99*n).div_ceil(100)-1], "processing_max_ms":processing[n-1],
        "mean_headroom_percent":100.*(1.-busy/duration), "worst_headroom_percent":100.*(1.-max_load),
        "processing_misses":processing_misses,
        "wall_deadline_misses":req.paced.then_some(wall_misses),
        "worst_start_delay_ms":req.paced.then_some(wake_delay),
        "minimum_wall_slack_ms":req.paced.then_some(slack),
        "worst_wall_headroom_percent":req.paced.then_some(100.*wall_margin),
        "basis":"monotonic elapsed, includes scheduling stalls, not CPU utilization or device xruns"
    })
}

fn log(epoch: Instant, applied: &[Applied], blocks: &[Block], size: usize) -> Vec<Value> {
    applied
        .iter()
        .map(|e| {
            let block = &blocks[e.frame / size];
            json!({
                "frame":e.frame,"param":e.param,"value":e.value,
                "source":if e.received.is_some() {"stdin"} else {"script"},
                "block_start_frame":block.first, "block_ready_ms":ms(block.done - epoch),
                "received_ms":e.received.map(|t| ms(t.saturating_duration_since(epoch))),
                "input_to_apply_ms":e.received.map(|t| ms(e.accepted - t)),
                "input_to_block_ready_ms":e.received.map(|t| ms(block.done - t))
            })
        })
        .collect()
}

fn pace(epoch: Instant, frame: usize) {
    let due = epoch + Duration::from_secs_f64(seconds(frame));
    if let Some(wait) = due.checked_duration_since(Instant::now()) {
        thread::sleep(wait);
    }
}

#[derive(Default)]
struct Levels {
    raw_peak: f32,
    peak: f32,
    raw_wrap_step: f32,
    wrap_step: f32,
    last_20ms_peak: f32,
    last_raw: Stereo,
    last: Stereo,
    first_changed: Option<usize>,
}

impl Prepared<'_> {
    fn sample(
        &mut self,
        frame: usize,
        gain: f32,
        tone: f32,
        levels: &mut Levels,
    ) -> Result<Stereo, String> {
        let w = &self.window;
        let position = frame % w.len;
        let x = if self.passes.is_empty() {
            // Play the actual printed clip or ducked focus. Its words have
            // already had common trim applied, and loops reset tone history.
            if position == 0 {
                self.printed_low = [0.; 2];
            }
            std::array::from_fn(|ch| {
                let sample = self.reference[position][ch];
                self.printed_low[ch] += 0.12 * (sample - self.printed_low[ch]);
                sample + tone * (sample - self.printed_low[ch])
            })
        } else {
            let pass = &mut self.passes[frame / w.len];
            let i = w.start + position;
            pass.cursor.advance();
            pass.state
                .tick(self.layer, &pass.cursor, i, self.cc[i], tone)
        };
        // Exact period: fade the edges, don't overlap or read outside the phrase.
        let edge = position.min(w.len - 1 - position);
        let fade = if edge < w.fade {
            smooth(edge as f32 / w.fade as f32)
        } else {
            1.
        };
        let mut output = [0.; 2];
        for ch in 0..2 {
            let focus = if self.passes.is_empty() {
                (x[ch] * gain).round()
            } else {
                (x[ch] * gain * self.gain * PCM).round()
            };
            if !focus.is_finite() || focus.abs() > LIMIT * PCM {
                return Err(format!(
                    "preview focus exceeds safe range at frame {frame}; lower gain"
                ));
            }
            if focus != self.reference[position][ch] {
                levels.first_changed.get_or_insert(frame);
            }
            let raw = (self.backing[position][ch] + focus as i32) as f32;
            if raw.abs() > LIMIT * PCM {
                return Err(format!(
                    "preview mix exceeds safe range at frame {frame}; lower gain"
                ));
            }
            let word = (raw * fade).round();
            levels.raw_peak = levels.raw_peak.max(raw.abs());
            levels.peak = levels.peak.max(word.abs());
            if position == 0 && frame > 0 {
                levels.raw_wrap_step = levels.raw_wrap_step.max((raw - levels.last_raw[ch]).abs());
                levels.wrap_step = levels.wrap_step.max((word - levels.last[ch]).abs());
            }
            if w.len - position <= RATE / 50 {
                levels.last_20ms_peak = levels.last_20ms_peak.max(raw.abs());
            }
            levels.last_raw[ch] = raw;
            levels.last[ch] = word;
            output[ch] = word;
        }
        Ok(output)
    }
}

pub(super) fn run(
    req: &Request,
    prepared: &mut Prepared<'_>,
    inbox: Option<&live::Inbox>,
) -> Result<(Vec<Stereo>, Value), String> {
    let total = prepared.window.total;
    let mut audio = vec![[0.; 2]; total];
    let mut blocks = Vec::with_capacity(total.div_ceil(req.block_frames));
    let mut panel = Panel {
        gain: Ramp::new(1.),
        tone: Ramp::new(0.),
        applied: Vec::with_capacity(MAX_EDITS * 2),
    };
    let mut levels = Levels::default();
    let mut script = req.edits.iter().peekable();
    if inbox.is_some() {
        writeln!(
            io::stderr().lock(),
            r#"{{"preview":"ready","frames":{total},"rate":{RATE},"version":"{}"}}"#,
            env!("CARGO_PKG_VERSION")
        )
        .map_err(|e| format!("signal preview ready: {e}"))?;
    }
    let epoch = Instant::now();
    for (index, block) in audio.chunks_mut(req.block_frames).enumerate() {
        let first = index * req.block_frames;
        if req.paced {
            pace(epoch, first);
        }
        let begin = Instant::now();
        if let Some(rx) = inbox {
            for message in rx.try_iter() {
                let (at, change) = message?;
                panel.apply(first, change.param, change.value, Some(at));
            }
        }
        for (offset, sample) in block.iter_mut().enumerate() {
            let frame = first + offset;
            while script.peek().is_some_and(|e| e.frame == frame) {
                let edit = script.next().unwrap();
                panel.apply(frame, edit.param, edit.value, None);
            }
            *sample = prepared.sample(frame, panel.gain.next(), panel.tone.next(), &mut levels)?;
        }
        blocks.push(Block {
            first,
            end: first + block.len(),
            begin,
            done: Instant::now(),
        });
    }
    if req.paced {
        pace(epoch, total);
    }
    let elapsed = epoch.elapsed();
    let verified = panel.applied.first().map_or(total, |e| e.frame);
    if let Some(at) = levels.first_changed
        && at < verified
    {
        return Err(format!(
            "preview differs from offline before edits at frame {at}"
        ));
    }
    let report = json!({
        "ok":true,"command":"preview","hardware_output":false,"rate":RATE,
        "synthesized_layer": req.layer, "voice":prepared.layer.voice,
        "frames":total, "loops":req.loops,"loop_frames":prepared.window.len,
        "block_frames":req.block_frames,"paced":req.paced,"live":req.live,
        "ramp_frames":RAMP,"edge_fade_frames":prepared.window.fade,
        "offline_equal_frames_before_edits_pre_fade":verified,
        "first_changed_frame_pre_fade":levels.first_changed,
        "peak":levels.peak/PCM,"peak_pre_fade":levels.raw_peak/PCM,
        "max_wrap_step":levels.wrap_step/PCM,"max_wrap_step_pre_fade":levels.raw_wrap_step/PCM,
        "last_20ms_peak_pre_fade":levels.last_20ms_peak/PCM,
        "tail":"no appended tail; reset to warm score state at wrap, not feedback carry",
        "edits":log(epoch,&panel.applied,&blocks,req.block_frames),
        "timing":timing(epoch, elapsed, &blocks, req)
    });
    Ok((audio, report))
}
