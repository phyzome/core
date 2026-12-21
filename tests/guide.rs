//! The skill and every guide topic tell the truth about this binary.
//!
//! The texts follow one markup, so this test can check them on every build:
//!
//! - Every code span is classified. `phyzome …` is a command: its command
//!   word and arguments must match a form of the binary's usage, `guide` and
//!   `schema` names must exist, and a command without placeholders (upper-case
//!   words such as FILE, JSON) is run and must succeed. A JSON span with `op`
//!   is an edit and is applied with `edit`. `voice: control LOW–HIGH` (or
//!   `control LOW–HIGH`, or one value) is a starting range: the control must
//!   apply to that voice and the range must lie inside its limits. Any other
//!   name (op, voice, control, field, recipe, schema name, topic, output key,
//!   enum value, environment variable) must be one the binary has. Anything
//!   else fails.
//! - A number about a control must be in a range span: a sentence that names
//!   a control or a voice may contain no other number.
//! - Fenced `sh` blocks run in order with `sh -e` in a working folder and
//!   must succeed; a line starting with `! ` must fail instead. The skill's
//!   blocks run first, in an empty folder; each topic then works on a copy of
//!   what they left (audio files removed), so the topics can name `song.json`.
//!
//! What runs where: a release build runs every example. A debug build skips
//! the examples that synthesize audio (`render`, `audition`, `deliver`,
//! `preview`, `fit FILE JSON`), since a debug synthesizer is slow;
//! `PHYZOME_GUIDE_RENDER=1` runs them anyway. `PHYZOME_GUIDE_REPORT=FILE`
//! writes the counts as JSON.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_phyzome");
const RENDERING: [&str; 5] = ["render", "audition", "deliver", "preview", "fit"];

struct Env {
    home: PathBuf,
    cache: PathBuf,
    bin_dir: PathBuf,
}

impl Env {
    fn new(root: &Path) -> Self {
        let home = root.join("home");
        for d in [".claude", ".codex", ".config/opencode"] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        let cache = root.join("cache");
        fs::create_dir_all(&cache).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        }
        // `phyzome` on PATH, as an installed binary would be.
        let bin_dir = root.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(BIN, bin_dir.join("phyzome")).unwrap();
        #[cfg(unix)]
        {
            fs::create_dir_all(home.join(".local/bin")).unwrap();
            std::os::unix::fs::symlink(BIN, home.join(".local/bin/phyzome")).unwrap();
        }
        Env {
            home,
            cache,
            bin_dir,
        }
    }

    fn cmd(&self, program: &str, dir: &Path) -> Command {
        let mut c = Command::new(program);
        c.current_dir(dir)
            .env("HOME", &self.home)
            .env("PHYZOME_CACHE_DIR", &self.cache)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin_dir.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            );
        for v in [
            "PHYZOME_CACHE",
            "PHYZOME_CACHE_LOG",
            "PHYZOME_CACHE_MAX_BYTES",
            "PHYZOME_METERS",
        ] {
            c.env_remove(v);
        }
        c
    }

    fn phyzome(&self, dir: &Path, args: &[&str]) -> Output {
        self.cmd(BIN, dir).args(args).output().unwrap()
    }

    fn json(&self, dir: &Path, args: &[&str]) -> Value {
        let out = self.phyzome(dir, args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn pitch_recipe_detects_the_written_key() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let env = Env::new(dir);
    env.json(
        dir,
        &[
            "new",
            "tone.json",
            r#"{"title":"Pitch","bpm":120,"beats":2,"layers":[{"id":"lead","voice":"poly"}]}"#,
        ],
    );
    env.json(
        dir,
        &[
            "edit",
            "tone.json",
            r#"{"op":"insert","layer":"lead","note":{"beat":0,"len":2,"key":57,"vel":90}}"#,
        ],
    );
    env.json(dir, &["render", "tone.json", "print"]);
    let report = env.json(dir, &["audio", "pitch", "print/mix.wav"]);
    let notes = report["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["key"], 57);
    assert!((notes[0]["hz"].as_f64().unwrap() - 220.).abs() < 3.);

    // The general debug guide runner skips commands that read rendered WAVs.
    // Exercise both published snap recipes against the synthetic print here.
    let guide = env.phyzome(dir, &["guide", "pitch"]);
    let text = String::from_utf8(guide.stdout).unwrap();
    let mut recipes = text
        .lines()
        .filter_map(|line| line.strip_prefix("phyzome audio snap "));
    for (ms, strength, vibrato) in [(0, 1.0, 0.0), (50, 0.65, 0.8)] {
        let args = words(recipes.next().expect("missing pitch guide snap example"));
        let [wav, options] = args.as_slice() else {
            panic!("expected WAV and snap options: {args:?}");
        };
        let snap = env.json(dir, &["audio", "snap", wav, options]);
        assert_eq!(snap["source"], report["source"]);
        assert_eq!(snap["options"]["retune_ms"], ms);
        assert_eq!(snap["options"]["strength"], strength);
        assert_eq!(snap["options"]["vibrato"], vibrato);
    }
    assert!(
        recipes.next().is_none(),
        "untested pitch guide snap example"
    );
}

/// Everything the binary says it has.
#[derive(Default)]
struct Catalog {
    names: BTreeSet<String>,
    commands: BTreeSet<String>,
    forms: Vec<Vec<String>>,
    topics: BTreeSet<String>,
    schema_names: BTreeSet<String>,
    /// Controls: name -> (voice -> (min, max)).
    limits: BTreeMap<String, BTreeMap<String, (f64, f64)>>,
    /// Plain words that make a sentence "about a control".
    control_words: BTreeSet<String>,
    voices: Vec<String>,
    binary: Vec<u8>,
    /// Error texts the binary printed while the catalog was built.
    messages: String,
    /// The one-line advice `diagnose` and `suggest` give.
    advice: Vec<String>,
}

fn collect_keys(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                out.insert(k.clone());
                collect_keys(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_keys(x, out)),
        Value::String(s)
            if !s.is_empty()
                && s.len() <= 40
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-@".contains(c)) =>
        {
            out.insert(s.clone());
        }
        _ => {}
    }
}

/// Numeric limits of schema properties by name, where every occurrence agrees.
fn schema_limits(v: &Value, out: &mut BTreeMap<String, Option<(f64, f64)>>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::Object(props)) = m.get("properties") {
                for (k, p) in props {
                    let lo = p["minimum"].as_f64().or(p["exclusiveMinimum"].as_f64());
                    let hi = p["maximum"].as_f64();
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        let e = out.entry(k.clone()).or_insert(Some((lo, hi)));
                        if *e != Some((lo, hi)) {
                            *e = None;
                        }
                    }
                }
            }
            m.values().for_each(|x| schema_limits(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| schema_limits(x, out)),
        _ => {}
    }
}

/// The usage forms as token lists; `[x y]` groups are optional, `a|b` literals
/// alternatives.
fn parse_forms(usage: &str) -> Vec<Vec<String>> {
    usage
        .trim_start_matches("phyzome ")
        .split(" | ")
        .map(|f| {
            let mut out = vec![];
            let mut group = String::new();
            let mut depth = 0;
            for word in f.split(' ') {
                if depth > 0 || word.starts_with('[') {
                    depth += word.matches('[').count();
                    depth -= word.matches(']').count();
                    if !group.is_empty() {
                        group.push(' ');
                    }
                    group.push_str(word);
                    if depth == 0 {
                        out.push(std::mem::take(&mut group));
                    }
                } else {
                    out.push(word.to_string());
                }
            }
            out
        })
        .collect()
}

fn placeholder(word: &str) -> bool {
    let stem = word.split('.').next().unwrap_or("");
    stem.len() >= 2
        && stem.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && stem
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Does `words` (after `phyzome`) match a usage form?
fn matches_form(form: &[String], words: &[String]) -> bool {
    fn token_ok(pattern: &str, word: &str) -> bool {
        if placeholder(pattern) {
            return true;
        }
        pattern.split('|').any(|alt| alt == word) || (placeholder(word) && pattern == word)
    }
    fn go(form: &[String], words: &[String]) -> bool {
        match form.first() {
            None => words.is_empty(),
            Some(t) if t.starts_with('[') => {
                let inner: Vec<String> = t
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .split(' ')
                    .map(String::from)
                    .collect();
                // Skip the group, or take it whole.
                if go(&form[1..], words) {
                    return true;
                }
                let alts: Vec<Vec<String>> = if inner.len() == 1 {
                    inner[0].split('|').map(|a| vec![a.to_string()]).collect()
                } else {
                    vec![inner]
                };
                alts.iter().any(|alt| {
                    words.len() >= alt.len()
                        && alt.iter().zip(words).all(|(p, w)| token_ok(p, w))
                        && go(&form[1..], &words[alt.len()..])
                })
            }
            Some(t) if t.contains('|') && t.contains("--") => {
                // `AGENT|--dir DIR`: either one word, or --dir and a word.
                (words.first().is_some_and(|w| !w.starts_with('-'))
                    && go(&form[2.min(form.len())..], &words[1..]))
                    || (words.len() >= 2 && words[0] == "--dir" && go(&form[2..], &words[2..]))
            }
            Some(t) => words.first().is_some_and(|w| token_ok(t, w)) && go(&form[1..], &words[1..]),
        }
    }
    go(form, words)
}

impl Catalog {
    fn new(env: &Env, dir: &Path) -> Self {
        let mut c = Catalog::default();
        let help = env.json(dir, &["help"]);
        let usage = help["usage"].as_str().unwrap().to_string();
        c.forms = parse_forms(&usage);
        for f in &c.forms {
            c.commands.insert(f[0].clone());
            for w in f {
                for part in w.trim_matches(['[', ']']).split(['|', ' ']) {
                    if !part.is_empty() {
                        c.names.insert(part.to_string());
                    }
                }
            }
        }
        let params = env.json(dir, &["params"]);
        c.voices = params["voices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        let all_voices: Vec<String> = c.voices.clone();
        let add = |c: &mut Catalog, name: &str, voices: &[String], lo: f64, hi: f64| {
            let e = c.limits.entry(name.to_string()).or_default();
            for v in voices {
                e.insert(v.clone(), (lo, hi));
            }
            // The `clip` lane shares its name with an audio clip, which
            // the guides write about in plain prose.
            if name != "clip" {
                c.control_words.insert(name.to_string());
            }
        };
        for p in params["params"].as_array().unwrap() {
            let voices: Vec<String> = p["voices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            add(
                &mut c,
                p["param"].as_str().unwrap(),
                &voices,
                p["min"].as_f64().unwrap(),
                p["max"].as_f64().unwrap(),
            );
        }
        // Static-only fields and the layer fields every voice has.
        for (name, spec) in params["set"]["static_only"].as_object().unwrap() {
            if let (Some(lo), Some(hi)) = (spec["min"].as_f64(), spec["max"].as_f64()) {
                let voices = match name.as_str() {
                    "attack_ms" | "release_ms" => {
                        vec!["poly".into(), "round".into(), "velvet".into()]
                    }
                    _ => all_voices.clone(),
                };
                add(&mut c, name, &voices, lo, hi);
            }
            c.control_words.insert(name.clone());
        }
        for (name, spec) in params["performance"].as_object().unwrap() {
            let voices: Vec<String> = spec["voices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            c.control_words.insert(name.clone());
            if let (Some(lo), Some(hi)) = (spec["min"].as_f64(), spec["max"].as_f64()) {
                // A performance field can share a name with a drum field
                // (decay_ms): each voice keeps the limits that apply to it.
                for v in voices {
                    c.limits
                        .entry(name.clone())
                        .or_default()
                        .entry(v)
                        .or_insert((lo, hi));
                }
            }
        }
        for v in &c.voices {
            c.control_words.insert(v.clone());
        }
        for w in ["velocity", "cutoff", "detune", "resonance", "lfo"] {
            c.control_words.insert(w.into());
        }
        collect_keys(&params, &mut c.names);
        // Schema: names, every field, every enum and const value; limits of
        // plain fields such as key and vel.
        let schema = env.json(dir, &["schema"]);
        for n in schema["names"].as_array().unwrap() {
            c.schema_names.insert(n.as_str().unwrap().into());
        }
        collect_keys(&schema, &mut c.names);
        let mut fields = BTreeMap::new();
        schema_limits(&schema, &mut fields);
        // Plain fields (key, vel, bpm, and layer fields such as tone that every
        // voice has) take their schema limits for every voice, unless a
        // control already gave that voice its own.
        for (name, lim) in fields {
            if let Some((lo, hi)) = lim {
                let e = c.limits.entry(name).or_default();
                for v in &all_voices {
                    e.entry(v.clone()).or_insert((lo, hi));
                }
            }
        }
        collect_keys(&env.json(dir, &["recipes"]), &mut c.names);
        collect_keys(&env.json(dir, &["musician"]), &mut c.names);
        let guide = env.json(dir, &["guide"]);
        for t in guide["topics"].as_array().unwrap() {
            c.topics.insert(t["topic"].as_str().unwrap().into());
        }
        c.names.extend(c.topics.iter().cloned());
        c.binary = fs::read(BIN).unwrap();
        c.harvest(env, dir);
        c
    }

    /// The keys and short values of the outputs the texts talk about, from a
    /// one-bar piece made here (quick to synthesize even in a debug build),
    /// and the texts of some refusals.
    fn harvest(&mut self, env: &Env, root: &Path) {
        let dir = root.join("harvest");
        fs::create_dir_all(&dir).unwrap();
        let ok = |c: &mut Catalog, args: &[&str]| collect_keys(&env.json(&dir, args), &mut c.names);
        ok(
            self,
            &[
                "new",
                "t.json",
                r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"},{"id":"kick","voice":"thump"}]}"#,
            ],
        );
        ok(
            self,
            &[
                "edit",
                "t.json",
                r#"[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":4,"step":2,"chord":[57,60,64],"gate":1}},{"op":"pattern","pattern":{"layer":"kick","start":0,"end":4,"step":1,"key":33}}]"#,
            ],
        );
        ok(
            self,
            &[
                "diff",
                "t.json",
                r#"[{"op":"lane","layer":"pad","lane":{"param":"tone","points":[{"beat":0,"value":0.4}]}},{"op":"set","layer":"pad","param":"tone","value":0.3}]"#,
            ],
        );
        ok(self, &["inspect", "t.json", "--revision"]);
        ok(self, &["take", "t.json", "save", "a"]);
        ok(
            self,
            &[
                "edit",
                "t.json",
                r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#,
            ],
        );
        ok(self, &["take", "t.json", "save", "b"]);
        ok(self, &["take", "t.json", "list"]);
        ok(self, &["undo", "t.json"]);
        ok(self, &["redo", "t.json"]);
        let out = env
            .cmd(BIN, &dir)
            .args(["render", "t.json", "print"])
            .env("PHYZOME_METERS", "1")
            .env("PHYZOME_CACHE_LOG", "1")
            .output()
            .unwrap();
        assert!(out.status.success());
        for line in String::from_utf8_lossy(&out.stderr).lines() {
            collect_keys(&serde_json::from_str(line).unwrap(), &mut self.names);
        }
        // A render that needs a common trim, so the keys that name what
        // forced it are known names too.
        ok(
            self,
            &[
                "new",
                "loud.json",
                r#"{"title":"loud","bpm":120,"bars":1,"layers":[{"id":"a","voice":"thump","gain":2},{"id":"b","voice":"thump","gain":2},{"id":"c","voice":"thump","gain":2}]}"#,
            ],
        );
        ok(
            self,
            &[
                "edit",
                "loud.json",
                r#"[{"op":"pattern","pattern":{"layer":"a","start":0,"end":4,"step":1,"key":33,"vel":127}},{"op":"pattern","pattern":{"layer":"b","start":0,"end":4,"step":1,"key":33,"vel":127}},{"op":"pattern","pattern":{"layer":"c","start":0,"end":4,"step":1,"key":33,"vel":127}}]"#,
            ],
        );
        let loud = env.json(&dir, &["render", "loud.json", "loud"]);
        assert!(loud["common_trim_db"].as_f64().unwrap() < 0., "{loud}");
        collect_keys(&loud, &mut self.names);
        let d = env.json(&dir, &["diagnose", "t.json", "print/mix.wav"]);
        collect_keys(&d, &mut self.names);
        for line in d["advice"].as_object().unwrap().values() {
            self.advice.push(line.as_str().unwrap().to_string());
        }
        let v = env.json(
            &dir,
            &[
                "suggest",
                "t.json",
                r#"{"layer":"pad","from":0,"at":2,"range":[48,72]}"#,
            ],
        );
        collect_keys(&v, &mut self.names);
        self.advice.push(v["advice"].as_str().unwrap().to_string());
        ok(
            self,
            &["audition", "t.json", "a.wav", r#"{"start":0,"end":2}"#],
        );
        ok(
            self,
            &[
                "audition",
                "t.json",
                "ab.wav",
                r#"{"start":0,"end":2,"compare":["a","b"]}"#,
            ],
        );
        ok(
            self,
            &["fit", r#"{"seconds":2,"markers":[{"id":"x","at":1}]}"#],
        );
        ok(
            self,
            &[
                "fit",
                "t.json",
                r#"{"seconds":2,"markers":[{"id":"x","at":1,"land":"note"}],"target_lufs":-20}"#,
            ],
        );
        ok(self, &["deliver", "t.json", "d.wav", r#"{"seconds":2}"#]);
        ok(self, &["deliver", "t.json", "p.wav", r#"{"seconds":9}"#]);
        ok(
            self,
            &[
                "deliver",
                "t.json",
                "c.wav",
                r#"{"seconds":1,"fade_seconds":0}"#,
            ],
        );
        ok(self, &["deliver", "t.json", "w.wav", r#"{"seconds":6}"#]);
        // A chord change the suggester can improve.
        ok(
            self,
            &[
                "new",
                "s.json",
                r#"{"title":"s","bpm":60,"beats":8,"layers":[{"id":"bed","voice":"poly"}]}"#,
            ],
        );
        ok(
            self,
            &[
                "edit",
                "s.json",
                r#"[{"op":"insert","layer":"bed","note":{"beat":0,"len":8,"key":48,"vel":70}},{"op":"insert","layer":"bed","note":{"beat":0,"len":4,"key":60,"vel":66}},{"op":"insert","layer":"bed","note":{"beat":0,"len":4,"key":64,"vel":72}},{"op":"insert","layer":"bed","note":{"beat":4,"len":4,"key":60,"vel":60}},{"op":"insert","layer":"bed","note":{"beat":4,"len":4,"key":77,"vel":65}}]"#,
            ],
        );
        let v = env.json(
            &dir,
            &[
                "suggest",
                "s.json",
                r#"{"layer":"bed","from":0,"at":4,"range":[48,84]}"#,
            ],
        );
        collect_keys(&v, &mut self.names);
        assert_eq!(v["decision"], "option", "{v}");
        self.advice.push(v["advice"].as_str().unwrap().to_string());
        ok(
            self,
            &[
                "preview",
                "t.json",
                "pv.wav",
                r#"{"layer":"pad","start":0,"end":1,"loops":1}"#,
            ],
        );
        ok(self, &["cues", "t.json"]);
        ok(self, &["cache", "status"]);
        ok(self, &["skill", "targets"]);
        // Refusals: their texts, for spans that quote one.
        for args in [
            &[
                "edit",
                "t.json",
                r#"{"op":"set","layer":"pad","param":"drive","value":1.4}"#,
            ][..],
            &[
                "edit",
                "t.json",
                r#"{"op":"set","layer":"pad","param":"tone","value":0.3,"x":1}"#,
            ],
            &[
                "edit",
                "t.json",
                r#"{"op":"set","layer":"nope","param":"tone","value":0.3}"#,
            ],
            &[
                "edit",
                "t.json",
                r#"[{"op":"lane","layer":"pad","lane":{"param":"gain","points":[{"beat":0,"value":1}]}},{"op":"gesture","layer":"pad","gesture":{"id":"g","points":[{"beat":0,"value":0}],"links":[{"param":"gain","from":0,"to":1}]}}]"#,
            ],
            &[
                "new",
                "t.json",
                r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"}]}"#,
            ],
        ] {
            let out = env.phyzome(&dir, args);
            assert!(!out.status.success(), "{args:?}");
            let v: Value = serde_json::from_slice(&out.stderr).unwrap();
            collect_keys(&v, &mut self.names);
            self.messages.push_str(v["error"].as_str().unwrap());
            self.messages.push('\n');
        }
        // A response that cannot be written (stdout is a full device): the
        // error object gains `completed`. Without /dev/full (macOS), the
        // key's presence in the binary stands in.
        if Path::new("/dev/full").exists() {
            let full = fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap();
            let out = env
                .cmd(BIN, &dir)
                .arg("--version")
                .stdout(full)
                .output()
                .unwrap();
            collect_keys(
                &serde_json::from_slice(&out.stderr).unwrap(),
                &mut self.names,
            );
        } else if self.in_binary("\"completed\"") || self.in_binary("completed") {
            self.names.insert("completed".into());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    fn in_binary(&self, text: &str) -> bool {
        self.binary
            .windows(text.len())
            .any(|w| w == text.as_bytes())
    }
}

#[derive(Default)]
struct Tally {
    names: usize,
    ranges: usize,
    commands_checked: usize,
    examples_run: usize,
    examples_skipped: usize,
    edits_applied: usize,
    sentences_checked: usize,
    failures: Vec<String>,
}

/// Shell words, honouring single quotes (all the texts use).
fn words(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for ch in s.chars() {
        match ch {
            '\'' => {
                quoted = !quoted;
                any = true;
            }
            ' ' if !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            _ => {
                cur.push(ch);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

fn number(s: &str) -> Option<f64> {
    s.replace('\u{2212}', "-").parse().ok()
}

/// `voice[, voice]: name LOW–HIGH`, `name LOW–HIGH` or `name VALUE`.
fn range_span(span: &str) -> Option<(Vec<String>, String, f64, f64)> {
    let (voices, rest) = match span.split_once(": ") {
        Some((v, r)) => (v.split(',').map(|x| x.trim().to_string()).collect(), r),
        None => (vec![], span),
    };
    let (name, value) = rest.split_once(' ')?;
    if !name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
        return None;
    }
    // Split LOW–HIGH on the en dash; a minus sign may start either side.
    let (lo, hi) = match value.split_once('–') {
        Some((a, b)) => (number(a)?, number(b)?),
        None => {
            let v = number(value)?;
            (v, v)
        }
    };
    Some((voices, name.to_string(), lo, hi))
}

fn is_identifier(s: &str) -> bool {
    if let Some(flag) = s.strip_prefix("--") {
        return !flag.is_empty() && flag.chars().all(|c| c.is_ascii_lowercase() || c == '-');
    }
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-@.".contains(c))
}

/// Code spans of one line, and the line with each span replaced by `§`.
fn spans(line: &str) -> (Vec<String>, String) {
    let mut out = vec![];
    let mut rest = String::new();
    let mut parts = line.split('`');
    rest.push_str(parts.next().unwrap_or(""));
    let mut inside = true;
    for p in parts {
        if inside {
            out.push(p.to_string());
            rest.push('§');
        } else {
            rest.push_str(p);
        }
        inside = !inside;
    }
    (out, rest)
}

/// Bare numbers in text (spans already removed): digit runs not inside a word.
fn bare_numbers(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit()
            && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'))
        {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == ',')
            {
                i += 1;
            }
            out.push(
                chars[start..i]
                    .iter()
                    .collect::<String>()
                    .trim_end_matches(['.', ','])
                    .to_string(),
            );
        }
        i += 1;
    }
    out
}

fn sentences(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        cur.push(c);
        if matches!(c, '.' | ';' | ':' | '?' | '!' | '|')
            && chars.get(i + 1).is_none_or(|n| n.is_whitespace())
        {
            out.push(std::mem::take(&mut cur));
        }
    }
    out.push(cur);
    out
}

struct Doc<'a> {
    name: &'a str,
    text: String,
}

impl Doc<'_> {
    /// (fenced sh blocks, prose lines).
    fn split(&self) -> (Vec<String>, Vec<String>) {
        let mut blocks = vec![];
        let mut prose = vec![];
        let mut block: Option<String> = None;
        let body = if self.text.starts_with("---\n") {
            let end = self.text[4..].find("\n---\n").unwrap() + 9;
            &self.text[end..]
        } else {
            &self.text[..]
        };
        for line in body.lines() {
            if let Some(b) = &mut block {
                if line == "```" {
                    blocks.push(block.take().unwrap());
                } else {
                    b.push_str(line);
                    b.push('\n');
                }
            } else if let Some(lang) = line.strip_prefix("```") {
                assert_eq!(lang, "sh", "{}: only sh blocks are allowed", self.name);
                block = Some(String::new());
            } else {
                prose.push(line.to_string());
            }
        }
        assert!(block.is_none(), "{}: unclosed block", self.name);
        (blocks, prose)
    }
}

struct Checker<'a> {
    env: &'a Env,
    cat: &'a Catalog,
    render: bool,
    t: Tally,
}

impl Checker<'_> {
    fn fail(&mut self, doc: &str, what: String) {
        self.t.failures.push(format!("{doc}: {what}"));
    }

    fn rendering(words: &[String]) -> bool {
        match words.first().map(String::as_str) {
            Some("fit") => words.len() == 3,
            Some(c) => RENDERING.contains(&c),
            None => false,
        }
    }

    fn run_block(&mut self, doc: &str, dir: &Path, block: &str) {
        // A debug build replaces each line that synthesizes, or reads a WAV a
        // synthesizing line wrote, with `:`; see the module comment.
        let script: String = block
            .lines()
            .map(|l| {
                let cmd = words(l.trim_start_matches("! "));
                let skip = cmd.first().is_some_and(|w| w == "phyzome" || w == "\"$p\"")
                    && (Self::rendering(&cmd[1..]) || cmd.iter().any(|w| w.ends_with(".wav")));
                if skip && !self.render {
                    self.t.examples_skipped += 1;
                    ":"
                } else {
                    l
                }
            })
            .map(|l| match l.strip_prefix("! ") {
                Some(cmd) => format!(
                    "if {cmd}; then echo 'expected a refusal: {}' >&2; exit 1; fi\n",
                    cmd.replace('\'', "")
                ),
                None => format!("{l}\n"),
            })
            .collect();
        let out = self
            .env
            .cmd("sh", dir)
            .args(["-e", "-c", &script])
            .output()
            .unwrap();
        self.t.examples_run += 1;
        if !out.status.success() {
            self.fail(
                doc,
                format!(
                    "block failed:\n{block}\nstderr: {}",
                    String::from_utf8_lossy(&out.stderr)
                ),
            );
        }
    }

    fn command_span(&mut self, doc: &str, dir: &Path, span: &str) {
        let w = words(span);
        let rest = &w[1..];
        self.t.commands_checked += 1;
        let Some(first) = rest.first() else {
            return self.fail(doc, format!("`{span}`: no command"));
        };
        if !self.cat.commands.contains(first.as_str()) {
            return self.fail(doc, format!("`{span}`: no command {first}"));
        }
        if !self.cat.forms.iter().any(|f| matches_form(f, rest)) {
            if rest.len() == 1 {
                // `phyzome new`: naming a command, not running it.
                return;
            }
            return self.fail(doc, format!("`{span}`: matches no usage form"));
        }
        match (first.as_str(), rest.get(1)) {
            ("guide", Some(t)) if !placeholder(t) && !self.cat.topics.contains(t) => {
                return self.fail(doc, format!("`{span}`: no topic {t}"));
            }
            ("schema", Some(n)) if !placeholder(n) && !self.cat.schema_names.contains(n) => {
                return self.fail(doc, format!("`{span}`: no schema name {n}"));
            }
            _ => {}
        }
        if rest.iter().any(|x| placeholder(x)) {
            return;
        }
        if Self::rendering(rest) && !self.render {
            self.t.examples_skipped += 1;
            return;
        }
        let args: Vec<&str> = rest.iter().map(String::as_str).collect();
        let out = self.env.phyzome(dir, &args);
        self.t.examples_run += 1;
        if !out.status.success() {
            self.fail(
                doc,
                format!("`{span}` failed: {}", String::from_utf8_lossy(&out.stderr)),
            );
        }
    }

    fn edit_span(&mut self, doc: &str, dir: &Path, span: &str, v: &Value) {
        let ops: Vec<&Value> = match v {
            Value::Array(a) => a.iter().collect(),
            o => vec![o],
        };
        if ops.iter().any(|o| o.get("op").is_none()) {
            return self.fail(doc, format!("`{span}`: JSON that is not an edit op"));
        }
        let out = self.env.phyzome(dir, &["edit", "song.json", span]);
        self.t.edits_applied += 1;
        if !out.status.success() {
            self.fail(
                doc,
                format!(
                    "edit `{span}` failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                ),
            );
        }
    }

    fn range(&mut self, doc: &str, span: &str, voices: &[String], name: &str, lo: f64, hi: f64) {
        self.t.ranges += 1;
        let Some(by_voice) = self.cat.limits.get(name) else {
            return self.fail(
                doc,
                format!("`{span}`: {name} is not a control with limits"),
            );
        };
        if lo > hi {
            return self.fail(doc, format!("`{span}`: the range is reversed"));
        }
        let voices: Vec<String> = if voices.is_empty() {
            let first = by_voice.values().next().copied();
            if by_voice.values().any(|l| Some(*l) != first) {
                return self.fail(
                    doc,
                    format!("`{span}`: {name} has different limits per voice; name the voice"),
                );
            }
            by_voice.keys().cloned().collect()
        } else {
            voices.to_vec()
        };
        for v in &voices {
            match by_voice.get(v) {
                None => self.fail(doc, format!("`{span}`: {name} does not apply to {v}")),
                Some(&(min, max)) if lo < min || hi > max => self.fail(
                    doc,
                    format!("`{span}`: outside {name}'s limits {min}..={max} for {v}"),
                ),
                _ => {}
            }
        }
    }

    fn span(&mut self, doc: &str, dir: &Path, span: &str) {
        let cat = self.cat;
        if matches!(span, "phyzome" | "phyzome --help" | "phyzome -h") {
            // The documented ways to ask for help (the bare form exits 1).
            self.t.commands_checked += 1;
            return;
        }
        if span.starts_with("phyzome ") || doc == "skill" && span.starts_with("\"$p\" ") {
            return self.command_span(doc, dir, span);
        }
        let first = span.split(' ').next().unwrap_or("");
        if span.contains(' ') && cat.commands.contains(first) {
            // A form named without `phyzome` (`fit FILE JSON`, `take restore`):
            // every word must be a word of one of that command's forms.
            self.t.commands_checked += 1;
            let ok = span.split(' ').all(|w| {
                placeholder(w)
                    || cat.forms.iter().filter(|f| f[0] == first).any(|f| {
                        f.iter().any(|t| {
                            t.trim_matches(['[', ']'])
                                .split(['|', ' '])
                                .any(|alt| alt == w)
                        })
                    })
            });
            if !ok {
                self.fail(doc, format!("`{span}`: not a form of {first}"));
            }
            return;
        }
        if span.contains(' ')
            && span.chars().all(|c| c.is_ascii_lowercase() || c == ' ')
            && (cat.messages.contains(span) || cat.in_binary(span))
        {
            // A phrase from the binary's own messages (`must be in`).
            self.t.names += 1;
            return;
        }
        if span.starts_with('{') || span.starts_with('[') {
            let Ok(v) = serde_json::from_str::<Value>(span) else {
                return self.fail(doc, format!("`{span}`: not JSON"));
            };
            let scalars = v
                .as_array()
                .is_some_and(|a| a.iter().all(|x| !x.is_object() && !x.is_array()));
            if scalars {
                return;
            }
            return self.edit_span(doc, dir, span, &v);
        }
        if let Some((k, val)) = span.strip_prefix('"').and_then(|s| s.split_once("\":")) {
            self.t.names += 1;
            if !cat.names.contains(k) || serde_json::from_str::<Value>(val).is_err() {
                self.fail(doc, format!("`{span}`: unknown field or bad value"));
            }
            return;
        }
        if let Some((voices, name, lo, hi)) = range_span(span) {
            return self.range(doc, span, &voices, &name, lo, hi);
        }
        if let Some((var, _)) = span.split_once('=')
            && var.starts_with("PHYZOME_")
            && cat.in_binary(var)
        {
            self.t.names += 1;
            return;
        }
        // Rhythm strings, file names and placeholders.
        if span.chars().all(|c| "xX.".contains(c))
            || [".json", ".wav", ".mid", "/"]
                .iter()
                .any(|e| span.ends_with(e))
            || placeholder(span)
        {
            return;
        }
        // A key path into an output (`candidates[].bpm`): every part a name.
        if span.contains("[]") || span.contains('.') && !span.contains(' ') && !span.ends_with('.')
        {
            let parts: Vec<&str> = span
                .split(['.', '[', ']'])
                .filter(|p| !p.is_empty())
                .collect();
            if !parts.is_empty() && parts.iter().all(|p| is_identifier(p)) {
                self.t.names += 1;
                if let Some(p) = parts.iter().find(|p| !cat.names.contains(**p)) {
                    self.fail(doc, format!("`{span}`: the binary has no name {p}"));
                }
                return;
            }
        }
        if is_identifier(span) {
            self.t.names += 1;
            let known = cat.names.contains(span)
                || cat.limits.contains_key(span)
                || cat.voices.iter().any(|v| v == span)
                || (span.starts_with("PHYZOME_") && cat.in_binary(span));
            if !known {
                self.fail(doc, format!("`{span}`: the binary has no such name"));
            }
            return;
        }
        self.fail(
            doc,
            format!("`{span}`: not a command, edit, range or known name"),
        );
    }

    fn prose(&mut self, doc: &str, dir: &Path, lines: &[String]) {
        for line in lines {
            if line.trim_start().starts_with('#') {
                continue;
            }
            let (spans, rest) = spans(line);
            for s in &spans {
                self.span(doc, dir, s);
            }
            // Numbers about controls must be range spans.
            let all_spans_line = line.to_string();
            let mut next_span = 0;
            for sentence in sentences(&rest) {
                let count = sentence.matches('§').count();
                let here = &spans[next_span..next_span + count];
                next_span += count;
                self.t.sentences_checked += 1;
                let numbers = bare_numbers(&sentence);
                if numbers.is_empty() {
                    continue;
                }
                let lower = sentence.to_lowercase();
                let words_here: Vec<&str> = lower
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .filter(|w| !w.is_empty())
                    .collect();
                let mentions_plain = words_here
                    .iter()
                    .any(|w| self.cat.control_words.contains(*w));
                // Spans in the same sentence: the § markers, in order.
                let span_hits = here.iter().any(|s| {
                    self.cat.control_words.contains(s.as_str()) || range_span(s).is_some()
                });
                if mentions_plain || span_hits {
                    self.fail(
                        doc,
                        format!(
                            "numbers {numbers:?} in a sentence about a control, outside a range span: {:?} (line: {all_spans_line:?})",
                            sentence.trim()
                        ),
                    );
                }
            }
        }
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        let kind = e.file_type().unwrap();
        if kind.is_dir() {
            // Exports (audio) stay behind; projects, takes and history come.
            if p.join(".phyzome-export").exists() {
                continue;
            }
            copy_tree(&p, &to.join(e.file_name()));
        } else if p.extension().is_none_or(|x| x != "wav") {
            fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

fn skill_and_topics(env: &Env, dir: &Path) -> Vec<(String, String)> {
    let skill = env.phyzome(dir, &["skill"]);
    assert!(skill.status.success());
    let mut docs = vec![(
        "skill".to_string(),
        String::from_utf8(skill.stdout).unwrap(),
    )];
    let list = env.json(dir, &["guide"]);
    for t in list["topics"].as_array().unwrap() {
        let name = t["topic"].as_str().unwrap();
        let out = env.phyzome(dir, &["guide", name]);
        assert!(out.status.success(), "guide {name}");
        docs.push((name.to_string(), String::from_utf8(out.stdout).unwrap()));
    }
    docs
}

#[test]
fn the_guidance_names_only_what_the_binary_has_and_its_examples_run() {
    let temp = tempfile::tempdir().unwrap();
    let env = Env::new(temp.path());
    let workdir = temp.path().join("work");
    fs::create_dir_all(&workdir).unwrap();
    let cat = Catalog::new(&env, &workdir);
    let render =
        !cfg!(debug_assertions) || std::env::var("PHYZOME_GUIDE_RENDER").is_ok_and(|v| v == "1");
    let mut ck = Checker {
        env: &env,
        cat: &cat,
        render,
        t: Tally::default(),
    };
    let docs = skill_and_topics(&env, &workdir);
    // The skill's examples build the working folder the topics start from.
    let base = temp.path().join("base");
    fs::create_dir_all(&base).unwrap();
    for (name, text) in &docs {
        let doc = Doc {
            name,
            text: text.clone(),
        };
        let (blocks, prose) = doc.split();
        let dir = if name == "skill" {
            base.clone()
        } else {
            let d = temp.path().join(format!("doc-{name}"));
            copy_tree(&base, &d);
            d
        };
        if name == "skill" {
            // The card defines the executable and guarded edit helper for later blocks.
            ck.run_block(name, &dir, &blocks.join("\n"));
        } else {
            for b in &blocks {
                ck.run_block(name, &dir, b);
            }
        }
        if name == "skill" {
            // Topics start from the skill's result, without its audio.
            let clean = temp.path().join("base-clean");
            copy_tree(&base, &clean);
            fs::remove_dir_all(&base).unwrap();
            fs::rename(&clean, &base).unwrap();
        }
        ck.prose(name, &dir, &prose);
        if name != "skill" {
            let _ = fs::remove_dir_all(&dir);
        }
    }
    // Every advice line of diagnose and suggest names a topic that exists.
    assert!(cat.advice.len() >= 7, "{:?}", cat.advice);
    for line in &cat.advice {
        let topic = line
            .rsplit_once("More: phyzome guide ")
            .map(|(_, t)| t.trim_end_matches('.'))
            .unwrap_or_else(|| panic!("advice without a topic: {line}"));
        assert!(
            cat.topics.contains(topic),
            "advice names no topic {topic}: {line}"
        );
    }
    let t = &ck.t;
    let report = json!({
        "documents": docs.len(), "names_checked": t.names, "ranges_checked": t.ranges,
        "commands_checked": t.commands_checked, "examples_run": t.examples_run,
        "examples_skipped_debug": t.examples_skipped, "edits_applied": t.edits_applied,
        "sentences_checked": t.sentences_checked, "failures": t.failures,
    });
    if let Ok(path) = std::env::var("PHYZOME_GUIDE_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    eprintln!("{report}");
    assert!(
        t.failures.is_empty(),
        "{} failures:\n{}",
        t.failures.len(),
        t.failures.join("\n")
    );
    assert!(t.ranges >= 40 && t.names >= 200, "too few checks: {report}");
}

#[test]
fn r4_first_screen_runs_without_phyzome_on_path() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let env = Env::new(dir);
    let text = String::from_utf8(env.phyzome(dir, &["skill"]).stdout).unwrap();
    let body = text.split_once("\n---\n").unwrap().1.trim_start();
    assert!(
        body.starts_with("# PHYZOME — quick start"),
        "missing first-screen card"
    );
    let (card, rest) = body.split_once("## Ground rules").unwrap();
    assert!(card.lines().count() <= 20 && rest.contains("## 6."));
    assert!(card.lines().all(|line| line.chars().count() <= 100));
    let script = card
        .split_once("```sh\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    for required in [
        " new ",
        " diff ",
        " edit ",
        "--revision",
        "--if-match",
        " deliver ",
    ] {
        assert!(script.contains(required), "{required}");
    }
    // No tools at all on PATH (not even python3 or jq): the helper needs neither.
    let tools = dir.join("tools");
    fs::create_dir(&tools).unwrap();
    let out = env
        .cmd("/bin/sh", dir)
        .env("PATH", &tools)
        .args([
            "-ec",
            &format!("if command -v phyzome; then exit 90; fi\n{script}"),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let replies: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // Three replies now: `diff --revision` prints a bare revision, consumed
    // by the helper, not a fourth JSON object.
    let [new, edit, delivery] = replies.as_slice() else {
        panic!("{replies:?}")
    };
    assert_eq!(new["frames"], 480000);
    assert_eq!(edit["changed"], true);
    assert_eq!(delivery["command"], "deliver");
    assert_eq!(delivery["frames"], 480000);
    let wav = fs::read(dir.join("ten.wav")).unwrap();
    assert_eq!(wav.len(), 44 + 480000 * 6);
    assert!(wav[44..].iter().any(|&v| v != 0));

    // Race the published helper, not a separate hand-written guarded edit.
    let setup = script.split_once("\"$p\" new ").unwrap().0;
    let race = r#"
real=$p
intervene() {
  "$real" "$@" || return 1
  if [ "$1" = diff ]; then
    "$real" edit ten.json '{"op":"set","layer":"a","param":"gain","value":0.2}' >/dev/null
  fi
}
p=intervene
change ten.json '{"op":"set","layer":"a","param":"gain","value":0.3}'
"#;
    let refused = env
        .cmd("/bin/sh", dir)
        .env("PATH", &tools)
        .args(["-ec", &format!("{setup}\n{race}")])
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("stale revision"));
    assert_eq!(
        env.json(dir, &["inspect", "ten.json"])["layers"][0]["gain"],
        0.2
    );
    let saved = fs::read(dir.join("ten.json")).unwrap();
    for (invalid, reason) in [
        (r#"{"ops":[]}"#, "missing field `op`"),
        (
            r#"{"op":"pattern","pattern":{"layer":"a","start":0,"end":4,"step":1,"key":60,"chord":[60,64]}}"#,
            "exactly one",
        ),
    ] {
        let bad = env.phyzome(dir, &["diff", "ten.json", invalid]);
        assert_eq!(bad.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&bad.stderr).contains(reason));
        assert_eq!(fs::read(dir.join("ten.json")).unwrap(), saved);
    }
}

#[test]
fn r4_first_screen_names_capture_replay_recipes_and_needs_no_scripting_tool() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let env = Env::new(dir);
    let text = String::from_utf8(env.phyzome(dir, &["skill"]).stdout).unwrap();
    let body = text.split_once("\n---\n").unwrap().1.trim_start();
    let (card, _) = body.split_once("## Ground rules").unwrap();
    for form in ["`capture`", "`replay`", "phyzome guide recipes"] {
        assert!(card.contains(form), "card missing {form}");
    }
    let lower = card.to_lowercase();
    assert!(!lower.contains("python"), "{card}");
    assert!(!lower.contains("jq"), "{card}");
}

#[test]
fn r4_compose_and_edit_rules() {
    let temp = tempfile::tempdir().unwrap();
    let env = Env::new(temp.path());
    let text = String::from_utf8(env.phyzome(temp.path(), &["skill"]).stdout).unwrap();
    let compose = text.split_once("## 2.").unwrap().0;
    for rule in [
        "beats = seconds × bpm / 60",
        "tempo map",
        "$HOME/.local/bin/phyzome",
        "\"$(cat ops.json)\"",
        "string",
        "envelope",
        "decay_ms",
        "exactly one",
        "`key`",
        "`chord`",
        "`held`",
        "pitch_bend",
        "take1/mix.wav",
        "not the delivered",
    ] {
        assert!(compose.contains(rule), "compose missing {rule}");
    }
    for rule in [
        "gain_db",
        "absolute",
        "6.02",
        "0.40",
        "0.45",
        "silence",
        "before",
        r#""param":"gain_db","by":3"#,
        r#""param":"tone","by":0.05"#,
        "0.593266",
        "refused",
        "--if-match",
        "params --voice",
        "schema edit",
        "\"values\":",
        "\"op\":\"notes\"",
        "@ops.json",
        "standard input",
        "diff song.json - < ops.json",
    ] {
        assert!(text.contains(rule), "skill missing {rule}");
    }
    assert!(!text.contains("upgrade"), "the skill must not name upgrade");
    let commands = include_str!("../COMMANDS.md");
    assert!(commands.contains("Preflight every edit"));
}

/// `@file`/`-` are not special to `edit`/`diff`; every JSON argument, on
/// any command, accepts them. `@PATH` refuses a symbolic link or a file
/// with more than one hard link, and the ground rule says so.
#[test]
fn the_ground_rule_covers_every_json_argument_and_the_link_restriction() {
    let temp = tempfile::tempdir().unwrap();
    let env = Env::new(temp.path());
    let text = String::from_utf8(env.phyzome(temp.path(), &["skill"]).stdout).unwrap();
    let rules = text.split_once("## Ground rules").unwrap().1;
    let rules = rules.split_once("## 1.").unwrap().0;
    let rule = rules
        .lines()
        .find(|l| l.contains("@ops.json"))
        .unwrap_or_else(|| panic!("no ground rule names @ops.json: {rules}"));
    assert!(
        !rule.contains("direct `edit` or `diff`") && !rule.contains("edit` or `diff`"),
        "still restricts @file/- to edit and diff: {rule}"
    );
    assert!(
        rule.contains("Any JSON argument") || rule.contains("every JSON argument"),
        "does not say every JSON argument can use @file/-: {rule}"
    );
    assert!(
        rule.contains("symbolic link"),
        "the ground rule does not name the link restriction: {rule}"
    );
}

/// Changing `voice` resets the `synth`/`drum` patch, not `tone` or the
/// layer's other fields.
#[test]
fn changing_voice_does_not_claim_tone_resets() {
    let temp = tempfile::tempdir().unwrap();
    let env = Env::new(temp.path());
    let text = String::from_utf8(env.phyzome(temp.path(), &["skill"]).stdout).unwrap();
    let synths = text
        .split_once("**Synths.**")
        .unwrap()
        .1
        .split_once("**Defaults")
        .unwrap()
        .0;
    assert!(
        !synths.contains("resets that layer's patch"),
        "still implies tone (named in the same sentence) resets: {synths}"
    );
    assert!(
        synths.contains("not `tone`"),
        "does not say tone survives a voice change: {synths}"
    );
}

#[test]
fn the_skill_is_well_formed_and_the_repository_copy_is_identical() {
    let temp = tempfile::tempdir().unwrap();
    let env = Env::new(temp.path());
    let out = env.phyzome(temp.path(), &["skill"]);
    assert!(out.status.success() && out.stderr.is_empty());
    let text = String::from_utf8(out.stdout).unwrap();
    let front = text
        .strip_prefix("---\n")
        .and_then(|t| t.split_once("\n---\n"))
        .expect("front matter");
    let mut fields = BTreeMap::new();
    for line in front.0.lines() {
        let (k, v) = line.split_once(": ").expect("one key per line");
        fields.insert(k, v);
    }
    assert_eq!(
        fields.keys().copied().collect::<Vec<_>>(),
        ["description", "name"]
    );
    assert_eq!(fields["name"], "phyzome");
    let description = fields["description"];
    assert!(!description.is_empty() && description.chars().count() <= 1024);
    // YAML plain scalars must not hold ": " or start with a special character.
    assert!(
        !description.contains(": ")
            && !description
                .starts_with(['"', '\'', '[', '{', '>', '|', '*', '&', '!', '%', '@', '`'])
    );
    let body_words = front.1.split_whitespace().count();
    assert!(body_words <= 1500, "the skill body has {body_words} words");
    // The repository's skill is this output, byte for byte.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join(".opencode/skills/phyzome/SKILL.md");
    let copy = fs::read(&repo).unwrap_or_else(|e| panic!("{}: {e}", repo.display()));
    assert!(
        copy == text.as_bytes(),
        ".opencode/skills/phyzome/SKILL.md differs from `phyzome skill`; copy the output there"
    );
}

#[test]
fn every_topic_is_listed_short_and_reachable() {
    let temp = tempfile::tempdir().unwrap();
    let env = Env::new(temp.path());
    let list = env.json(temp.path(), &["guide"]);
    let topics = list["topics"].as_array().unwrap();
    assert!(topics.len() >= 15);
    for t in topics {
        let name = t["topic"].as_str().unwrap();
        let summary = t["summary"].as_str().unwrap();
        assert!(
            !summary.is_empty() && summary.ends_with('.'),
            "{name}: {summary:?}"
        );
        let out = env.phyzome(temp.path(), &["guide", name]);
        assert!(out.status.success() && out.stderr.is_empty(), "{name}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.starts_with("# "), "{name}");
        let words = text.split_whitespace().count();
        assert_eq!(t["words"], json!(words));
        // The contract is longer by nature (commands, outputs, inputs and the
        // promise for project files); the rest load on demand.
        let ceiling = if name == "contract" { 1900 } else { 600 };
        assert!(words <= ceiling, "{name} has {words} words");
    }
    let contract = env.phyzome(temp.path(), &["guide", "contract"]);
    let file = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.md")).unwrap();
    assert_eq!(contract.stdout, file, "guide contract is docs/contract.md");
    // An unknown topic is refused with the list.
    let out = env.phyzome(temp.path(), &["guide", "nope"]);
    assert_eq!(out.status.code(), Some(1));
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    let msg = err["error"].as_str().unwrap();
    assert!(
        msg.contains("unknown guide topic") && msg.contains("mixing") && msg.contains("contract")
    );
    assert!(out.stdout.is_empty());
}

// The README and the install notes name the version in prose, where a version
// change is easy to forget.
#[test]
fn the_readme_and_the_install_notes_name_this_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = env!("CARGO_PKG_VERSION");
    let readme = fs::read_to_string(root.join("README.md")).unwrap();
    let line = readme
        .lines()
        .find(|line| line.starts_with("Version "))
        .expect("the README has a version line");
    assert_eq!(
        line,
        format!("Version {version}. Licensed under MIT or Apache-2.0.")
    );
    let install = fs::read_to_string(root.join("docs/install.md")).unwrap();
    let pin = install
        .lines()
        .find(|line| line.starts_with("- **Pin a version:**"))
        .expect("the install notes show how to pin a version");
    assert!(
        pin.contains(&format!("/install | sh -s -- {version}`")),
        "the pin example names another version: {pin}"
    );
}

#[test]
fn the_markup_helpers_read_what_the_texts_write() {
    assert_eq!(
        range_span("round: tone 0.28–0.44"),
        Some((vec!["round".into()], "tone".into(), 0.28, 0.44))
    );
    assert_eq!(
        range_span("poly: pan -0.15–-0.06"),
        Some((vec!["poly".into()], "pan".into(), -0.15, -0.06))
    );
    assert_eq!(
        range_span("eq_db -3–3"),
        Some((vec![], "eq_db".into(), -3., 3.))
    );
    assert_eq!(range_span("gain 1"), Some((vec![], "gain".into(), 1., 1.)));
    assert_eq!(range_span("phyzome guide bass"), None);
    assert_eq!(
        bare_numbers("a 4 s tail and 0.5, not G3 or ch1"),
        ["4", "0.5"]
    );
    assert_eq!(
        words("phyzome fit '{\"a\": 1}' x"),
        ["phyzome", "fit", "{\"a\": 1}", "x"]
    );
    let forms = parse_forms(
        "phyzome edit FILE JSON [--if-match HASH] | cache status|clear | skill install AGENT|--dir DIR [--force]",
    );
    let w = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    assert!(matches_form(&forms[0], &w("edit a.json {} --if-match abc")));
    assert!(matches_form(&forms[0], &w("edit a.json {}")));
    assert!(!matches_form(&forms[0], &w("edit a.json")));
    assert!(matches_form(&forms[1], &w("cache clear")));
    assert!(matches_form(&forms[2], &w("skill install claude --force")));
    assert!(matches_form(&forms[2], &w("skill install --dir /x")));
}
