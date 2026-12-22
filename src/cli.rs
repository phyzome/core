use crate::{
    control, diagnose, edit, memory, midi, model, pattern, recipes, render,
    store::{self, Step},
    timing,
};
use rustix::fs::{Mode, OFlags};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Every command form, `|`-separated. An installer reads `skill` and
/// `skill install` from it to learn what a binary can do, so keep each form
/// starting with its command word.
pub const USAGE: &str = "phyzome --version | help | skill | skill targets | skill install AGENT|--dir DIR [--create-home] [--force] [--dry-run] | skill uninstall AGENT|--dir DIR [--dry-run] | guide [TOPIC] | licences | params | params --voice VOICE | musician | schema [NAME] | schema edit OP | schema edit full | new FILE JSON | recipes [JSON] | diagnose FILE [MIX.wav] | suggest FILE JSON | preview FILE OUT.wav JSON | audition FILE OUT.wav JSON | fit JSON | fit FILE JSON | cues FILE [JSON] | deliver FILE OUT.wav JSON | inspect FILE [--revision] | summary FILE | watch FILE [--since CURSOR] | transport FILE prepare OUT.wav | transport FILE play|pause|position|seek RENDER_ID TOKEN TICK_US [FRAME] | levels FILE | diff FILE JSON | diff FILE JSON --revision | edit FILE JSON [--if-match HASH] | undo FILE [--if-match HASH] | redo FILE [--if-match HASH] | take FILE save NAME [--if-match HASH] | take FILE list | take FILE restore NAME [--if-match HASH] | take FILE mix JSON [--if-match HASH] | render FILE DIR | midi FILE MIDI | import MIDI FILE | cache status|clear | audio probe SOURCE.wav | audio pitch SOURCE.wav | audio slices SOURCE.wav | audio snap SOURCE.wav JSON | audio import PROJECT.json SOURCE.wav";

/// The one line an agent that has never met PHYZOME needs: what it is and
/// where the instructions are. `help` prints it, and every refusal of the
/// command line itself (no command, an unknown one, wrong arguments) carries it.
pub const HELP: &str = "PHYZOME is a headless music instrument: you write a score as JSON and it prints WAV audio. Start with `phyzome skill`, which prints the full working instructions; `phyzome guide` lists deeper topics and `phyzome schema` describes every input.";

/// The command words, as `help` lists them. `-h` and `--help` are spellings
/// of `help`.
pub const COMMANDS: [&str; 32] = [
    "audio",
    "--version",
    "help",
    "skill",
    "guide",
    "licences",
    "params",
    "musician",
    "schema",
    "new",
    "recipes",
    "diagnose",
    "suggest",
    "preview",
    "audition",
    "fit",
    "cues",
    "deliver",
    "inspect",
    "summary",
    "watch",
    "transport",
    "levels",
    "diff",
    "edit",
    "undo",
    "redo",
    "take",
    "render",
    "midi",
    "import",
    "cache",
];

fn known(command: &str) -> bool {
    COMMANDS.contains(&command) || command == "-h" || command == "--help" || command == "licenses"
}

/// What a successful command prints on stdout.
pub enum Output {
    /// One JSON object (every command but two).
    Json(Value),
    /// Markdown text (`skill`, `guide TOPIC`, `licences`) or one plain line
    /// (`diff FILE JSON --revision`).
    Text(Cow<'static, str>),
}

/// A refusal. `usage` marks a command line PHYZOME could not read (no
/// command, an unknown one, wrong arguments): its error object also carries
/// `help` and `usage`.
pub struct Failure {
    pub error: String,
    pub usage: bool,
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self {
            error,
            usage: false,
        }
    }
}

impl Failure {
    /// The error object written to stderr.
    pub fn report(&self) -> Value {
        let mut v = json!({"ok": false, "version": env!("CARGO_PKG_VERSION"), "error": self.error});
        if self.usage {
            v["help"] = json!(HELP);
            v["usage"] = json!(USAGE);
        }
        v
    }
}

/// The usage forms that start with `command`, for a wrong-arguments message.
/// Forms are separated by ` | `; a `|` without spaces stays inside a form.
fn forms(command: &str) -> Vec<&'static str> {
    let wanted = match command {
        "-h" | "--help" => "help",
        c => c,
    };
    USAGE
        .trim_start_matches("phyzome ")
        .split(" | ")
        .filter(|form| form.split_whitespace().next() == Some(wanted))
        .collect()
}

fn usage_failure(args: &[String]) -> Failure {
    let error = match args.first() {
        None => format!("no command given. {HELP}"),
        Some(c) if !known(c) => {
            format!("unknown command: {}. {HELP}", crate::model::clip(c))
        }
        Some(c) => format!(
            "wrong arguments for {c}; its forms are: phyzome {}. {HELP}",
            forms(c).join(" | phyzome ")
        ),
    };
    Failure { error, usage: true }
}

/// The number named in a `json_arg` oversize message: either the real
/// published bound of the position being read, or (`audio snap`, which has
/// none) the plain reading limit, named as that rather than as a bound of
/// the position.
enum SizeLabel {
    Bound(usize),
    ReadLimit,
}

/// `suggest`, `preview`, `audition` and `take mix` publish their bound only
/// through `phyzome schema` (their own constant is private to their
/// module); read it from there rather than guess a number that could drift.
fn schema_request_bound(key: &str) -> usize {
    crate::schema::command(None)
        .expect("schema command(None) does not fail")
        ["limits"]["request_bytes"][key]
        .as_u64()
        .expect("published request_bytes are integers") as usize
}

/// `-` reads standard input; `@PATH` reads that file; anything else is
/// returned unchanged, with no copy. Bounded so a JSON argument never holds
/// more than one byte over the largest command's own size limit in memory,
/// whichever of the three routes carried it. `label` names the position's
/// real bound for an oversize message; it is only evaluated if one is
/// printed, so computing it is never paid for by a success.
fn json_arg(source: &str, label: impl FnOnce() -> SizeLabel) -> Result<Cow<'_, str>, String> {
    if source != "-" && !source.starts_with('@') {
        return Ok(Cow::Borrowed(source));
    }
    let read_limit = edit::MAX_INPUT + 1;
    let (name, data): (String, Result<Vec<u8>, String>) = if source == "-" {
        (
            "standard input".to_string(),
            read_bounded(io::stdin(), read_limit, label),
        )
    } else {
        let path = &source[1..];
        if path.is_empty() {
            return Err(format!("{}: @ needs a path", model::clip(source)));
        }
        (
            clip_path(path),
            read_file(Path::new(path), read_limit, label),
        )
    };
    let data = data.map_err(|e| format!("{name}: {e}"))?;
    if data.is_empty() {
        return Err(format!("{name}: empty input"));
    }
    String::from_utf8(data)
        .map(Cow::Owned)
        .map_err(|_| format!("{name}: input is not UTF-8"))
}

/// `@PATH`'s file: a symbolic link, a file with more than one hard link, a
/// directory, a device or a FIFO are all refused, named by the caller (never
/// repeated here, so a long path cannot make a long message); a FIFO never
/// blocks, because this metadata check alone already answers "not a regular
/// file" before any `open` is attempted. A dangling link reads as a missing
/// file, a directory and a live link each name themselves (see
/// `not_regular_message`); that lookup never follows the final component
/// itself, so it cannot be fooled by a symlink into reading past this
/// directory. The open itself uses the same flags `store::regular` does
/// (read-only, no-follow, non-blocking, close-on-exec) and re-checks the
/// opened handle, guarding the race between the two checks. Unlike calling
/// `store::regular`, a failure of the open itself (no read permission, say)
/// is told apart from a failure of that second check: the former is
/// reported as the operating system's own reason, the latter as "expected a
/// regular file with one link" (still accurate there: a multiply-linked
/// file is exactly that). A file over `read_limit` is refused later by
/// `read_bounded`, not here, so both routes give the identical "too long"
/// message.
fn read_file(
    path: &Path,
    read_limit: usize,
    label: impl FnOnce() -> SizeLabel,
) -> Result<Vec<u8>, String> {
    let is_regular = |m: &fs::Metadata| m.is_file() && m.nlink() == 1;
    let meta = fs::symlink_metadata(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => "no such file".to_string(),
        _ => e.to_string(),
    })?;
    if !is_regular(&meta) {
        return Err(not_regular_message(path, &meta));
    }
    let file = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| e.to_string())?,
    );
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !is_regular(&opened) {
        return Err("expected a regular file with one link".to_string());
    }
    read_bounded(file, read_limit, label)
}

/// `meta` is `path`'s own metadata, never following its final component, and
/// is already known not to be a single-linked regular file: say which it is.
/// A dangling link and a missing file are the same fact to the caller, so
/// both read "no such file"; telling a dangling link from a live one takes
/// one further `metadata` call (which does follow), made only here, in this
/// error path, never on the path that accepts a file. A live link is named
/// as a link, not as "not a regular file" (true of a directory too, and
/// naming neither).
fn not_regular_message(path: &Path, meta: &fs::Metadata) -> String {
    if meta.is_symlink() {
        return match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => "no such file".to_string(),
            _ => "is a symbolic link".to_string(),
        };
    }
    if meta.is_dir() {
        return "is a directory".to_string();
    }
    "expected a regular file with one link".to_string()
}

/// Reads at most one byte over `read_limit` through a bounded reader, so the
/// caller can tell "within limit" from "longer" without ever holding more
/// than that much in memory. `read_limit` never moves (it is one byte over
/// `edit::MAX_INPUT`, deliberately, so a merely-oversize input still reaches
/// its own command's own, smaller check); `label` supplies only the number
/// named in the message, evaluated here because this is the one place that
/// is reached solely when it is about to be printed.
fn read_bounded(
    mut reader: impl Read,
    read_limit: usize,
    label: impl FnOnce() -> SizeLabel,
) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    reader
        .by_ref()
        .take(read_limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > read_limit {
        return Err(match label() {
            SizeLabel::Bound(bound) => {
                format!("exceeds the {bound}-byte bound for a JSON argument")
            }
            SizeLabel::ReadLimit => format!(
                "exceeds {read_limit} bytes, the limit for reading a JSON argument from @file or -"
            ),
        });
    }
    Ok(data)
}

/// Like `model::clip`, but for a path: clipped to the same 64 characters and
/// the same "(N bytes)" byte count, with the same ellipsis, but kept from
/// the end rather than the start, so a long absolute path still shows the
/// file name the caller is most likely to recognise instead of a run of
/// parent directories.
fn clip_path(path: &str) -> String {
    const MAX: usize = 64;
    if path.chars().count() <= MAX {
        return path.to_string();
    }
    let tail: String = {
        let mut chars: Vec<char> = path.chars().rev().take(MAX).collect();
        chars.reverse();
        chars.into_iter().collect()
    };
    format!("…{tail} ({} bytes)", path.len())
}

/// A live preview reads its own edits from standard input, so its request
/// cannot also come from there.
fn requests_live(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    value["live"].as_bool() == Some(true)
}

/// Run one command line. Every JSON success object carries `ok`, `command`
/// and `version`, except `inspect FILE`, which prints exactly the project.
pub fn run(args: impl Iterator<Item = OsString>) -> Result<Output, Failure> {
    let args: Vec<String> = args
        .map(|s| {
            s.into_string()
                .map_err(|_| "arguments must be UTF-8".to_string())
        })
        .collect::<Result<_, _>>()?;
    let Some(command) = args.first().map(String::as_str) else {
        return Err(usage_failure(&args));
    };
    match (command, &args[1..]) {
        ("skill", []) => return Ok(Output::Text(crate::guide::SKILL.into())),
        // The licence texts and the notices of the code built into the
        // binary, which travel with it. `licenses` is the same command.
        ("licences" | "licenses", []) => return Ok(Output::Text(crate::guide::LICENCES.into())),
        ("guide", [topic]) => return Ok(Output::Text(crate::guide::topic(topic)?.into())),
        ("inspect", [file]) => {
            return Ok(Output::Json(
                serde_json::to_value(store::load(Path::new(file))?).map_err(|e| e.to_string())?,
            ));
        }
        // Same checks as `diff FILE JSON`, same error on a bad project or
        // ops; only the revision is printed, so a shell helper never has to
        // pick it out of JSON text (which could hold user text that looks
        // like a revision field).
        ("diff", [file, input, flag]) if flag == "--revision" => {
            let input = json_arg(input, || SizeLabel::Bound(edit::MAX_INPUT))?;
            let revision = store::snapshot(Path::new(file), Some(&input))?["revision"]
                .as_str()
                .unwrap()
                .to_string();
            return Ok(Output::Text(format!("{revision}\n").into()));
        }
        _ => {}
    }
    let Some(mut value) = dispatch(command, &args[1..])? else {
        return Err(usage_failure(&args));
    };
    if let Some(object) = value.as_object_mut() {
        // The project a command changed or read, as given: an agent never
        // has to guess which file a response is about.
        if let ("edit" | "undo" | "redo" | "take" | "diff", Some(file)) = (command, args.get(1)) {
            object.entry("file").or_insert(json!(file));
        }
        object.entry("ok").or_insert(json!(true));
        object.entry("command").or_insert(json!(match command {
            "--version" => "version",
            "-h" | "--help" => "help",
            c => c,
        }));
        object
            .entry("version")
            .or_insert(json!(env!("CARGO_PKG_VERSION")));
    }
    Ok(Output::Json(value))
}

/// The JSON commands. `Ok(None)`: no such command, or wrong arguments.
fn dispatch(command: &str, rest: &[String]) -> Result<Option<Value>, String> {
    match (command, rest) {
        ("audio", [op, source]) if op == "probe" => {
            crate::media::probe(Path::new(source)).map(Some)
        }
        ("audio", [op, source]) if op == "pitch" => {
            crate::media::pitch(Path::new(source), None).map(Some)
        }
        ("audio", [op, source]) if op == "slices" => {
            crate::media::slices(Path::new(source)).map(Some)
        }
        ("audio", [op, source, options]) if op == "snap" => {
            let options = json_arg(options, || SizeLabel::ReadLimit)?;
            let snap = crate::snap::Snap::parse(&options)?;
            crate::media::pitch(Path::new(source), Some(snap)).map(Some)
        }
        ("audio", [op, file, source]) if op == "import" => {
            crate::media::import(Path::new(file), Path::new(source)).map(Some)
        }
        ("--help" | "-h" | "help", []) => Ok(Some(
            json!({"help": HELP, "usage": USAGE, "commands": COMMANDS.as_slice()}),
        )),
        ("--version", []) => Ok(Some(json!({}))),
        ("skill", [action]) if action == "targets" => crate::skill::targets().map(Some),
        ("skill", [action, more @ ..]) if action == "install" => {
            crate::skill::install(more).map(Some)
        }
        ("skill", [action, more @ ..]) if action == "uninstall" => {
            crate::skill::uninstall(more).map(Some)
        }
        ("guide", []) => Ok(Some(crate::guide::list())),
        ("params", []) => Ok(Some(control::catalog())),
        ("params", [flag, voice]) if flag == "--voice" => params_for_voice(voice).map(Some),
        ("musician", []) => Ok(Some(json!({
            "pitch":{"usage":"audio pitch SOURCE.wav","pitch_version":1,"read_only":true,
                "schema":"schema.outputs.pitch","frame_clock":"source","hop_ms":10,
                "window_ms":60,"range_hz":[65,1100],"a4_hz":440,
                "confidence_min":0.6,"unvoiced":"null pitch fields; zero confidence"},
            "slices":{"usage":"audio slices SOURCE.wav","read_only":true,
                "schema":"schema.outputs.slices","analysis_rate":48000,"max_seconds":30,
                "frame_clock":"converted clip, inclusive start, exclusive end"},
            "discovery": diagnose::catalog(),
            "snap":{"usage":"audio snap SOURCE.wav JSON","read_only":true,
                "options":crate::schema::snap_options(),"schema":"schema.outputs.snap",
                "confidence_min":0.8,"hop_ms":10,"root_zero":"C","ties":"lower without hysteresis",
                "apply":"clip set correction_cents",
                "size_limit":format!("none for JSON passed directly as an argument; @file and - are still read with a {}-byte limit", edit::MAX_INPUT + 1)},
            "recipes": recipes::catalog(),
            "preview": crate::audio::preview_catalog(),
            "audition": crate::audio::audition_catalog(),
            "transport": crate::transport::catalog(),
            "timing": timing::catalog(),
            "deliver": crate::audio::deliver_catalog(),
            "memory": memory::catalog(),
            "pattern": pattern::catalog(),
            "takes": store::takes_catalog(),
            "watch": {"usage":"watch FILE [--since CURSOR]","watch_version":1,"schema":"schema.outputs.watch",
                "poll":"Returns once with committed changes after CURSOR. Pass the returned cursor to the next poll.",
                "cursor":"64 lowercase hexadecimal characters",
                "resync":"A missing or unknown cursor returns no events and resync=true. Refresh the project snapshot."},
            "levels": {"usage":"levels FILE","levels_version":1,"schema":"schema.outputs.levels",
                "window_frames":48000,"measurement":"isolated stereo sample peak before ducking and trim",
                "gain":"amplitude","gain_db":"20 log10(gain) or silence","cache":"per layer"},
            "cache": crate::audio::cache_catalog()
        }))),
        ("schema", []) => crate::schema::command(None).map(Some),
        ("schema", [name]) if name == "edit" => Ok(Some(crate::schema::command_edit_index())),
        ("schema", [name]) => crate::schema::command(Some(name)).map(Some),
        ("schema", [input, full]) if input == "edit" && full == "full" => {
            crate::schema::command(Some(input)).map(Some)
        }
        ("schema", [input, op]) if input == "edit" => crate::schema::command_edit_op(op).map(Some),
        ("new", [file, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(crate::new::MAX_REQUEST))?;
            crate::new::run(Path::new(file), &input).map(Some)
        }
        ("recipes", []) => recipes::list("{}").map(Some),
        ("recipes", [input]) => {
            let input = json_arg(input, || SizeLabel::Bound(recipes::MAX_QUERY_WITH_POINTS))?;
            recipes::list(&input).map(Some)
        }
        ("diagnose", [file]) => diagnose::report(Path::new(file), None).map(Some),
        ("diagnose", [file, mix]) => {
            diagnose::report(Path::new(file), Some(Path::new(mix))).map(Some)
        }
        ("suggest", [file, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(schema_request_bound("suggest")))?;
            diagnose::suggest(Path::new(file), &input).map(Some)
        }
        ("preview", [file, out, input]) => {
            let resolved = json_arg(input, || SizeLabel::Bound(schema_request_bound("preview")))?;
            if input == "-" && requests_live(&resolved) {
                Err("a live preview reads its edits from standard input; \
                     pass the request as an argument or @file"
                    .to_string())
            } else {
                crate::audio::preview(Path::new(file), Path::new(out), &resolved).map(Some)
            }
        }
        ("audition", [file, out, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(schema_request_bound("audition")))?;
            crate::audio::audition(Path::new(file), Path::new(out), &input).map(Some)
        }
        ("fit", [input]) => {
            let input = json_arg(input, || SizeLabel::Bound(timing::MAX_REQUEST))?;
            timing::fit(&input).map(Some)
        }
        ("fit", [file, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(timing::MAX_REQUEST))?;
            crate::audio::fit_file(Path::new(file), &input).map(Some)
        }
        ("cues", [file]) => timing::cues(Path::new(file), None).map(Some),
        ("cues", [file, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(timing::MAX_CUES_REQUEST))?;
            timing::cues(Path::new(file), Some(&input)).map(Some)
        }
        ("deliver", [file, out, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(timing::MAX_REQUEST))?;
            crate::audio::deliver(Path::new(file), Path::new(out), &input).map(Some)
        }
        ("summary", [file]) => store::project_summary(Path::new(file)).map(Some),
        ("watch", [file]) => store::watch(Path::new(file), None).map(Some),
        ("transport", [file, op, out]) if op == "prepare" => {
            crate::audio::prepare(Path::new(file), Path::new(out)).map(Some)
        }
        ("transport", [file, op, id, token, tick, rest @ ..]) => {
            crate::transport::advance(Path::new(file), op, id, token, tick, rest).map(Some)
        }
        ("watch", [file, flag, cursor]) if flag == "--since" => {
            store::watch(Path::new(file), Some(cursor)).map(Some)
        }
        ("levels", [file]) => crate::audio::levels(Path::new(file)).map(Some),
        ("inspect", [file, flag]) if flag == "--revision" => {
            store::snapshot(Path::new(file), None).map(Some)
        }
        ("diff", [file, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(edit::MAX_INPUT))?;
            store::snapshot(Path::new(file), Some(&input)).map(Some)
        }
        ("edit", [file, input]) => {
            let input = json_arg(input, || SizeLabel::Bound(edit::MAX_INPUT))?;
            store::change(Path::new(file), Step::Edit(&input), None).map(Some)
        }
        ("edit", [file, input, flag, hash]) if flag == "--if-match" => {
            let input = json_arg(input, || SizeLabel::Bound(edit::MAX_INPUT))?;
            store::change(Path::new(file), Step::Edit(&input), Some(hash)).map(Some)
        }
        ("undo", [file]) => store::change(Path::new(file), Step::Undo, None).map(Some),
        ("undo", [file, flag, hash]) if flag == "--if-match" => {
            store::change(Path::new(file), Step::Undo, Some(hash)).map(Some)
        }
        ("redo", [file]) => store::change(Path::new(file), Step::Redo, None).map(Some),
        ("redo", [file, flag, hash]) if flag == "--if-match" => {
            store::change(Path::new(file), Step::Redo, Some(hash)).map(Some)
        }
        ("take", [file, rest @ ..]) => take(Path::new(file), rest),
        ("render", [file, dir]) => {
            let (meters, sources, replaced, project) =
                render::render(Path::new(file), Path::new(dir))?;
            Ok(Some(rendered(
                &project,
                Path::new(dir),
                meters,
                sources,
                replaced,
            )))
        }
        ("cache", [action]) if action == "status" || action == "clear" => {
            crate::audio::cache_command(action).map(Some)
        }
        ("midi", [file, output]) => {
            let project = store::load(Path::new(file))?;
            let data = midi::encode(&project)?;
            store::create_export(Path::new(output), &data)?;
            Ok(Some(json!({
                "file": output, "bytes": data.len(), "format": "Standard MIDI file, type 1",
                "ppq": crate::model::PPQ, "tracks": project.layers.len() + 1,
                "layers": project.layers.iter().map(|l| &l.id).collect::<Vec<_>>(),
            })))
        }
        ("import", [input, file]) => {
            let project = midi::decode(&store::read(Path::new(input), midi::MAX_BYTES)?)?;
            wrote(Path::new(file), &project).map(Some)
        }
        _ => Ok(None),
    }
}

/// `render`'s response: every file written, the length and the trim, so
/// nobody has to guess a path or re-read the export.
fn rendered(
    project: &model::Project,
    dir: &Path,
    meters: Value,
    sources: Value,
    replaced: bool,
) -> Value {
    let (_, frames) = crate::audio::grid(project);
    let path = |name: &str| dir.join(name).display().to_string();
    json!({
        "dir": dir.display().to_string(), "replaced": replaced,
        "mix": path("mix.wav"), "midi": path("song.mid"),
        "stems": project.layers.iter().filter(|l| l.group.is_none()).map(|l| json!({
            "layer": l.id, "file": path(&format!("stems/{}.wav", l.id)),
            // The stem's sample peak as written (after the common trim).
            "peak_dbfs": meters["stem_peak_dbfs"][&l.id],
        })).collect::<Vec<_>>(),
        "format": "WAV, 48000 Hz, stereo, 24-bit PCM; every file the same length",
        "frames": frames, "seconds": frames as f64 / 48_000., "tail_seconds": crate::audio::tail_seconds(project),
        "common_trim_db": meters["common_trim_db"], "tail_risk": meters["tail_risk"],
        // With a common trim: which stems (and how high the mix) set it.
        "loudest_before_trim": meters["loudest_before_trim"],
        "mix_peak_before_trim_dbfs": meters["mix_peak_before_trim_dbfs"],
        "synthesized": sources["synthesized"], "reused": sources["reused"], "silent": sources["silent"],
    })
}

/// `params` filtered to one voice: `controls`, `params` and
/// `patch_defaults` keep only that voice's rows; every other key is as
/// `params` gives it.
fn params_for_voice(voice: &str) -> Result<Value, String> {
    if !model::VOICES.contains(&voice) {
        return Err(format!(
            "unknown voice: {}; the voices are {}",
            model::clip(voice),
            model::VOICES.join(", ")
        ));
    }
    let mut value = control::catalog();
    let has_voice = |row: &Value| {
        row["voices"]
            .as_array()
            .is_some_and(|voices| voices.iter().any(|v| v.as_str() == Some(voice)))
    };
    for key in ["controls", "params"] {
        let kept: Vec<Value> = value[key]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| has_voice(row))
            .cloned()
            .collect();
        value[key] = json!(kept);
    }
    let patch = value["patch_defaults"]
        .get(voice)
        .cloned()
        .unwrap_or(json!({}));
    value["patch_defaults"] = json!({ voice: patch });
    value["voice"] = json!(voice);
    Ok(value)
}

/// Write a new project file and say what is in it.
fn wrote(file: &Path, project: &crate::model::Project) -> Result<Value, String> {
    store::create(file, &store::serialize(project)?)?;
    Ok(json!({
        "file": file.display().to_string(), "title": project.title, "bpm": project.bpm,
        "beats": project.beats, "seconds": project.clock().frame(project.beats) as f64 / 48_000., "seed": project.seed,
        "layers": project.layers.iter().map(|l| json!({
            "id": l.id, "voice": l.voice, "notes": l.notes.len()
        })).collect::<Vec<_>>(),
    }))
}

/// `take FILE save|list|restore|mix ...`, each with an optional guard where it
/// takes an argument.
fn take(file: &Path, rest: &[String]) -> Result<Option<Value>, String> {
    let (rest, guard) = match rest {
        [head @ .., flag, hash] if flag == "--if-match" => (head, Some(hash.as_str())),
        _ => (rest, None),
    };
    match (rest, guard) {
        ([action], None) if action == "list" => store::take_list(file),
        ([action, name], _) if action == "save" => store::take_save(file, name, guard),
        ([action, name], _) if action == "restore" => {
            store::change(file, Step::Restore(name), guard)
        }
        ([action, input], _) if action == "mix" => {
            let input = json_arg(input, || SizeLabel::Bound(schema_request_bound("take_mix")))?;
            store::change(file, Step::Mix(&input), guard)
        }
        _ => return Ok(None),
    }
    .map(Some)
}

#[cfg(test)]
mod tests {
    #[test]
    fn schema_edit_full_is_what_schema_name_prints() {
        let args = ["edit".to_string(), "full".to_string()];
        let printed = super::dispatch("schema", &args).unwrap().unwrap();
        let named = crate::schema::command(Some("edit")).unwrap();
        assert_eq!(printed.to_string(), named.to_string());
    }
}
