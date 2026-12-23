# Contract

What a script or an agent may rely on in PHYZOME, and what it may not.

0.5.1 is the first public version, and these promises start with it: 0.5.1 and every later 0.5.x, 0.6.x and 0.7.x release keep everything below. 0.6.0 removed, renamed and retyped nothing that 0.5.1 promised; it only added, as [What 0.6.0 added](#what-060-added) says. 0.5.0, a private build, had the same commands and outputs plus a demo command, removed in 0.5.1. A later minor version may change commands, outputs and inputs and will say what changed; project files are promised for longer ([below](#project-files)).

## Commands

- The command forms are the ones `phyzome help` lists under `usage`; each keeps its name, arguments and order, and new commands and forms may be added.
- A JSON argument is one shell argument: a JSON value, a dash for standard input, or an at sign and path for a file, with limits in [COMMANDS.md](../COMMANDS.md#interface). Paths are ordinary file paths.
- `phyzome`, `phyzome help`, `phyzome --help` and `phyzome -h` all say, in the field `help`, that `phyzome skill` prints the working instructions.

## Output and exit status

| Outcome | Exit status | stdout | stderr |
| --- | --- | --- | --- |
| success | 0 | one JSON object on one line | nothing, except the opt-in lines below |
| success of `skill`, `guide TOPIC` or `licences` | 0 | Markdown text | nothing |
| success (`diff FILE JSON --revision`) | 0 | the revision | nothing |
| refusal or failure | not 0 (1 for every refusal PHYZOME reports) | nothing | one JSON object on one line |

- Every JSON success object has `ok` true, `command` (a string) and `version` (the tool version as a string, as `phyzome --version` prints it).
- **The one exception:** `inspect FILE` prints exactly the project object, so it can be saved as a project file. Its `version` is the project format version, integer 1. `inspect FILE --revision` follows the rule above, holding the project under `project`.
- A check that runs and fails is a success: `fit FILE JSON` exits 0 with `pass` false.
- Every error object has `ok` false, `version` and `error` (a string). It may also have `completed` true: the operation finished but its response could not be written; don't repeat it. A command line PHYZOME cannot read (no command, an unknown command, wrong arguments) also gets `help` and `usage`, both strings.
- Exit status 0 means success. Every refusal or failure PHYZOME reports exits with 1 and its error object; a crash that PHYZOME could not report (a panic) exits non-zero with another code, such as 101, and may print no JSON. A bare `phyzome` is an unread command line: exit 1, with help in its error object. When the reader of stdout closes the pipe early (`phyzome schema` piped into head), the command still completes and exits 0 without a message.
- Opt-in lines on stderr, written only after a success: `PHYZOME_METERS=1` with `render` adds one JSON object of meters; `PHYZOME_CACHE_LOG=1` adds one JSON object under `phyzome_cache`; a live `preview` writes one JSON object when it is ready. Each carries `version`; with several, stderr has one object per line.
- **Polls take the writer lock.** A `watch` poll and every `transport` call take the same exclusive, non-blocking lock as a command that writes, and the lock is on the project's folder, not the file. So a poll and a writer, or two polls, on any project in the same folder can refuse each other: one exits 1 with an error (today `cannot lock output parent`) and writes nothing. Retry it.

## JSON fields

- **Outputs.** From 0.5.1 through 0.7.x no key of a success object is removed or renamed and no key changes its JSON type, at every depth: nested objects and the elements of arrays too (`candidates[].bpm`, `checks[].pass`, `stems[].file`, `windows[].audio.bands_dbfs`). Where `phyzome schema` declares a choice of types, that choice is the type: `levels` `layers[].gain_db` and `outline[].peak_dbfs` are a number or the string `silence`. New keys may be added: read what you need. Key order and spacing are not part of the contract.
- **Keys that appear only on request or when they apply:** `cues` `export` (on request); `tempo_map` in `cues` and `fit FILE JSON` (when the project has a tempo map); `video` in `cues`, with video_ms on its bars, beats and notes (when the project names a video). The snapshot below does not hold them.
- **The catalogs** `params`, `musician` and `schema` promise their top-level keys only: what lies below describes the binary and grows with it. Except `schema edit`, an index from 0.7.2: `schema edit full` prints the former output.
- **Edit diagnostics.** Successful `diff` and `edit` may include `warnings`, an array of strings about ineffective controls. Ordinary invalid batches report failing operations in order in `error` and save nothing. Diagnostic wording is not a machine-readable format.
- **Delivery.** Choose `gain` or `target_lufs`; neither means unity. `ceiling_dbtp` defaults to −1 even at unity. Limiting is opt-in. See `phyzome guide delivery`.
- **Keys that can be null.** Present but null when inapplicable: `cache status` `reason` (null when the cache is usable); delivery peak values when silence prevents measurement; `deliver` target and sample ceiling values when not requested, and in `fit FILE JSON` the same in `checks[]` along with `checks[].reason` (null when nothing stops the check); `fit JSON` `candidates[].markers[].reason`; `diagnose` `loudness`, `bands`, `audio_alignment` and each window's `audio` and `rms_delta_db` (null without a WAV, or where nothing was measured), every level in a window's `audio`, `bands_dbfs` values included (null in a silent window), each `bands.score_dbfs` value (null for a silent score), `windows[].longest_rest_beats` and `windows[].harmony.pedal_candidate` (null when there is none); `preview` `first_changed_frame_pre_fade` and the wall-clock `timing` figures (null when not measured); `render` `stems[].peak_dbfs` (a silent stem) and `mix_peak_before_trim_dbfs` (no trim); `audition` `layer_peaks_dbfs` (no `solo` or `mute`) and its values (a layer silent there); `audio pitch` and `audio snap` `observations[].hz`, `midi`, `key` and `cents`, and `audio snap` `observations[].target_key` (where no pitch was found); `audio probe` `integrated_lufs`, `peak_dbfs` and each window's `integrated_lufs` and `rms_dbfs` (in silence); `summary` and `take list` `active_take` (no active take); `cues` video_ms (before the video starts). A level that cannot be measured is null, not a number.
- **Inputs.** `phyzome schema` describes JSON inputs. Unknown fields are refused. The 0.5.1 syntax remains valid; delivery now checks true peak and may refuse previously accepted levels.
- **Projects.** The project format is version 1. Optional fields may be added; a project written without them keeps opening. Project files have their own promise, below.
- **Pitch analysis.** `audio pitch SOURCE.wav` is a read-only measurement with `pitch_version` 1, described by `schema.outputs.pitch` and `musician.pitch`. It changes neither `audio probe` nor project data. See `phyzome guide pitch` for source-frame timing and uncertainty.
- **Scale preview.** `audio snap SOURCE.wav JSON` proposes editable shifts. [Worked example](snap.md).
- **Slices.** `audio slices SOURCE.wav` uses converted frames.
- **Layers.** A layer may play notes or WAV clips. From 0.6.0, `audio probe` measures WAV input and `audio import` stages immutable bytes and a conversion. The `clip` edit records both hashes in the project. Keep the sibling .audio directory with the project, takes and history. `duck` and `clear_duck` set or remove sidechain attenuation. See `phyzome guide audio`. A dry audio-only score without lanes or gestures prints without the instrument tail.

tests/contract.rs pins the command list, each success object's keys and JSON types at every depth (the catalogs at the top level), the error object and the exit status against a committed snapshot, tests/contract.snapshot.json. Deliberate changes update it.

## What 0.6.0 added

Compared with 0.5.1:

- **Commands and forms:** `summary FILE`, `levels FILE`, `watch FILE`, `watch FILE --since CURSOR`, `transport FILE prepare OUT.wav`, `transport FILE play RENDER_ID TOKEN TICK_US` and the same with `pause`, `position` or `seek` (which adds `FRAME`), `audio probe SOURCE.wav`, `audio pitch SOURCE.wav`, `audio slices SOURCE.wav`, `audio snap SOURCE.wav JSON`, `audio import PROJECT.json SOURCE.wav`.
- **Edit ops:** `clip`, `duck`, `clear_duck`, `voice_processing`, `clear_voice_processing`, `resonators`, `clear_resonators`, `continuous`, `clear_continuous`, `video`, `clear_video`, `harmony`.
- **Inputs:** `tempo` takes `tempo_map`; `set` takes `gain_db`; a layer's `voice` may be `audio`; lanes and gesture links take `pitch_semitones`, `am_depth`, `fm_index`, `mod_ratio`, `ring_mix`, `noise_lowpass_hz`, `noise_highpass_hz`; `performance` takes `gear_num`, `gear_den`, `gear_mix`, `gear_phase`; `audition` takes `aligned`; `cues` takes `export`. Clips take optional `pitch`, `stretch`, `pitch_curve`, `speed_curve`, `stretch_curve`, `correction_cents`, `formant_preservation` (added or set; see `phyzome guide stretch`) and `beat_offset_frames`, set by `split` and `repeat` of a beat-placed clip, keeping pieces joined through tempo changes.
- **Keys on existing outputs:** `audition` `render_id`, `revision`, `source_version`; `take list` `active_take`, `takes[].active`; `params` `controls`; `musician` `levels`, `pitch`, `slices`, `snap`, `transport`, `watch`; `schema` `outputs`; the conditional keys above.
- **Format numbers.** `summary_version`, `levels_version`, `watch_version`, `transport_version`, `pitch_version` (`audio pitch`, `audio snap`), `slices_version`, cue `export`'s `version` are integers, each 1, each naming its output's format under the outputs rule; a break raises it. `phyzome schema` describes each under `outputs` except the cue export, whose keys `cues` prints.

## What 0.7.0 added

Added since 0.6.1:

- A dash or an at sign and path, at every JSON argument.
- `params --voice VOICE`, `schema edit OP` and `diff FILE JSON --revision`; `values` in a `set` op; the `notes` op.
- Rust 1.100 minimum (may rise in any minor release).

## What 0.7.1 added

Compared with 0.7.0, all optional; without them projects render identically:

- `set`: `cutoff_hz`, `resonance`, `pulse_width` (each also `auto`), `filter_mode`, `osc_wave`, `lfo2_hz`, `lfo2_depth`, `lfo2_wave`, `lfo2_target`, `sweep_semitones`, `sweep_ms`; more `lfo_wave` and `lfo_target`.
- Lanes and gesture links: `crush`, `fold`, `hard_clip`, `ping_pong`, `delay_sync_beats`, `noise_resonance`, `pulse_width`.
- `performance`: `fm_index`, `cutoff_tracking`, and the `mod_attack_ms`, `vel_mod_amount` and `noise_level` families.
- `resonators`: `resonator_key`, and up to eight modes.

## What 0.7.2 added

Compared with 0.7.1, all optional; without them projects render identically:

- Edit ops: `chop`, `groove`, `group`, `clear_group`. The voice `group` and a layer's `group`; a print holds the group's stem, not its layers'.
- Lanes and gesture links: `low_pass_hz`, `high_pass_hz`, `pass_resonance`, `dry`, `delay_level`, `room_level`.
- `set` on the lane targets listed in `params` under `set.lane`; `delta_to` in `velocity`; `cut` in `notes` and `pattern`.
- Higher `limits`.
- `deliver` and `fit FILE JSON`: `loudest`; the reply says if the target was met.
- `limiter_trim_db` beside `limited_frames`.
- `schema edit` prints an index, `schema edit full` the former output.

## What 0.7.3 added

Compared with 0.7.2, all optional; without them projects render identically:

- Lanes and gesture links: `lfo_sync_beats`, `vowel_sound`, `vowel_mix`.
- `performance`: `lfo_restart`, `lfo_start`.
- `duck`: `also`, `length_ms`.
- Higher limits for `lfo_hz` and `lfo2_hz`.

## What 0.7.5 added

Compared with 0.7.4, optional; without it projects render identically:

- A layer's `off`, a list of effects that are not heard, and the edit op `effects`, which changes it.

## What 0.7.7 added

- `saved_by` in [project files](#project-files) and `inspect`.

## Project files

1. **Saved by 0.5.1 or later:** a project file opens and renders in every later 0.x version.
2. **If the format must change** before a major version, the newer version will read the old format and convert it, not refuse the file. The `"version": 1` field of every project file says which format it is in. So far there is only format 1.
3. **A major version** (1.0 and later) may break project files or convert them.
4. **Sound.** The same version (one build of it) renders the same file to identical audio on the same machine. Later versions are meant to keep existing files sounding the same, but not bit for bit. A version that changes how existing files sound will say so in its release notes, and will be the first to record in each project file which version saved it. From 0.7.7 every save writes `saved_by`; earlier files have none.
5. **Not promised:** an older version opening a file saved by a newer one. 0.7.6 refuses `saved_by`.
6. **Exported files** are standard: WAV (48 kHz, 24-bit, stereo PCM) and Standard MIDI files stay usable whatever becomes of PHYZOME.

**Files from before 0.5.1.** Project files saved by earlier builds open in 0.5.1 unchanged and their undo history keeps working. Later versions are not held to them.

## Not covered

- The exact wording of error messages, beyond the structure above.
- The text of `phyzome skill` and of `guide` topics; they improve between releases.
- How long anything takes.
- The bytes of audio across machines or builds: another machine, operating system or compiler can differ in the last bits.
- The format of hidden files beside a project (undo, redo, takes), the stem cache and export manifests: PHYZOME reads its own, but they are not an interface.
- The content of `params`, `musician` and `schema` beyond their top-level keys (above).

Deeper: `phyzome guide errors`, `phyzome guide limits`.
