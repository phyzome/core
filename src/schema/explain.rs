//! A located message for a serde refusal. serde reports a line and column,
//! an agent needs the field, where it is and what is allowed. This only
//! describes a refusal that serde already made; it never decides one.
//!
//! The rule: find the JSON value (or key) at serde's line and column, then
//! the schema's finding for that same place, or, where serde stops at the end
//! of an object it buffered (an edit op), the first finding inside it in
//! input order. Only that finding carries serde's line and column. When no
//! finding can be tied to serde's position, serde's own words come first and
//! the first finding follows as a note without a position. A key given twice
//! is always reported as serde reports it, with its location in front.
use super::{dedup, same};
use crate::model::clip;
use serde_json::{Map, Value};

/// A short description of a JSON value: its type and, if short, the value.
pub(crate) fn kind(v: &Value) -> String {
    let text = clip(&v.to_string());
    match v {
        Value::Null => "null".into(),
        Value::Bool(_) => format!("boolean {text}"),
        Value::Number(_) => format!("number {text}"),
        Value::String(_) => format!("string {text}"),
        Value::Array(_) => "an array".into(),
        Value::Object(_) => "an object".into(),
    }
}

/// serde's refusal of `input` as the named input, located (see the module).
pub(crate) fn explain(name: &str, input: &str, error: &serde_json::Error) -> String {
    let serde_text = error.to_string();
    // Not JSON at all: say so in words that cannot be read as a field or an
    // op's content, keep serde's words and position, and show the text where
    // the parser stopped. The syntax error is the generic parser's: a typed
    // parse can stop earlier, on a data error before the slip.
    let value = match serde_json::from_str::<Value>(input) {
        Ok(value) => value,
        Err(e) if e.is_syntax() || e.is_eof() => return syntax(input, &e),
        Err(_) => return serde_text,
    };
    let Some(schema) = super::of(name) else {
        return serde_text;
    };
    let scan = Scan::new(input);
    let edit = name == "edit";
    let walk = Walk {
        defs: schema.get("$defs").and_then(Value::as_object),
        order: &scan,
    };
    let findings = walk.all(&schema, &value, edit);
    describe(input, error, &value, &scan, edit, &findings, 0..input.len())
}

fn describe(
    input: &str,
    error: &serde_json::Error,
    value: &Value,
    scan: &Scan,
    edit: bool,
    findings: &[Finding],
    span: std::ops::Range<usize>,
) -> String {
    // Tagged enum errors from serde's buffered content can have no
    // position. In a batch locate these at the end of the offending op.
    let mut serde_text = error.to_string();
    let (mut line, mut column) = (error.line(), error.column());
    if span.start > 0 {
        let pos = if line == 0 {
            span.end - 1
        } else {
            let suffix = format!(" at line {line} column {column}");
            if serde_text.ends_with(&suffix) {
                serde_text.truncate(serde_text.len() - suffix.len());
            }
            span.start + offset(&input[span.clone()], line, column)
        };
        let previous = &input.as_bytes()[..pos];
        line = 1 + previous.iter().filter(|&&b| b == b'\n').count();
        column = previous.iter().rev().take_while(|&&b| b != b'\n').count() + 1;
        serde_text.push_str(&format!(" at line {line} column {column}"));
    }
    let at = scan.locate(offset(input, line, column));
    let duplicate = scan
        .duplicates
        .iter()
        .find(|d| d.start <= at.offset && at.offset <= d.end);
    if serde_text.starts_with("duplicate field") || duplicate.is_some() {
        let parent = duplicate.map_or(at.parent.as_str(), |d| d.parent.as_str());
        return format!("{}{serde_text}", prefix(&segs_for(parent, value, edit)));
    }
    let inside =
        |f: &&Finding| at.pointer.is_empty() || f.pointer.starts_with(&format!("{}/", at.pointer));
    let tied = findings
        .iter()
        .find(|f| f.pointer == at.pointer && f.shape)
        .or_else(|| findings.iter().find(|f| f.pointer == at.pointer))
        .or_else(|| findings.iter().filter(inside).find(|f| f.shape))
        .or_else(|| findings.iter().find(inside));
    match (tied, findings.first()) {
        (Some(f), _) => format!("{} (at line {}, column {})", f.text, line, column),
        (None, Some(f)) => format!("{serde_text}; also: {}", f.text),
        (None, None) => serde_text,
    }
}

/// Recovery only after typed batch decoding failed. Keep each original JSON
/// slice (including duplicate keys) and map its coordinates back to the batch.
pub(crate) fn recover_batch(input: &str) -> Result<Vec<Result<crate::edit::Edit, String>>, String> {
    let value: Value =
        serde_json::from_str(input).map_err(|e| format!("invalid edit: {}", syntax(input, &e)))?;
    let items = value.as_array().expect("batch starts with [");
    crate::edit::check_count(items.len())?;
    let scan = Scan::new(input);
    let schema = super::of("edit").expect("edit schema");
    let walk = Walk {
        defs: schema.get("$defs").and_then(Value::as_object),
        order: &scan,
    };
    let root = walk.resolve(&schema["oneOf"][0]);
    let mut result = Vec::with_capacity(items.len());
    for span in scan
        .spans
        .iter()
        .filter(|s| !s.key && s.pointer.matches('/').count() == 1)
    {
        let i = result.len();
        let op = serde_json::from_str(&input[span.start..=span.end]).map_err(|e| {
            let mut findings = vec![];
            let mut path = vec![Seg::Op(i, label(&items[i], "op"), true)];
            walk.walk(root, &items[i], &mut path, &mut findings);
            let text = describe(
                input,
                &e,
                &value,
                &scan,
                true,
                &findings,
                span.start..span.end + 1,
            );
            if text.starts_with(&format!("op {i}")) {
                format!("invalid edit: {text}")
            } else {
                format!("invalid edit: op {i}: {text}")
            }
        });
        result.push(op);
    }
    Ok(result)
}

/// A JSON syntax error, in words: what the parser expected at that point and
/// the usual slip behind it, serde's own words with its line and column, and
/// the text just before (and after) the point where it stopped. It names no
/// field and no op: the text is not JSON yet, so nothing in it was read.
fn syntax(input: &str, error: &serde_json::Error) -> String {
    let serde_text = error.to_string();
    let hint = if error.is_eof() {
        "the input ended before every object, array or string was closed; a closing brace, bracket or quote may be missing"
    } else if serde_text.starts_with("key must be a string") {
        "an object key was expected here; a brace or bracket may be unclosed or misplaced, or a key is not in double quotes"
    } else if serde_text.starts_with("expected `,` or `}`") {
        "a comma or a closing brace was expected here; a comma may be missing between two fields, or a brace is unclosed"
    } else if serde_text.starts_with("expected `,` or `]`") {
        "a comma or a closing bracket was expected here; a comma may be missing between two elements, or a bracket is unclosed"
    } else if serde_text.starts_with("trailing comma") {
        "a comma before a closing brace or bracket is not allowed in JSON"
    } else if serde_text.starts_with("expected `:`") {
        "a colon was expected after the key"
    } else if serde_text.starts_with("expected value") || serde_text.starts_with("expected ident") {
        "a JSON value was expected here; strings need double quotes (not single quotes), and true, false and null are lower case"
    } else if serde_text.starts_with("trailing characters") {
        "there is more text after the end of the JSON value; a closing brace or bracket may be one too many"
    } else {
        "the text is not valid JSON at this point"
    };
    let at = offset(input, error.line(), error.column()).min(input.len());
    let mut start = at.saturating_sub(40);
    while !input.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (at + 1).min(input.len());
    while !input.is_char_boundary(end) {
        end += 1;
    }
    let mut after = (end + 12).min(input.len());
    while !input.is_char_boundary(after) {
        after += 1;
    }
    let flat = |s: &str| s.replace(['\n', '\r', '\t'], " ");
    // Valid JSON syntax, but a number no 64-bit float holds: not a slip of
    // punctuation, so not called a syntax error.
    let kind = if serde_text.starts_with("number out of range") {
        "a number is too large to read (beyond about 1.8e308; every limit in PHYZOME is far smaller)"
    } else {
        "JSON syntax error"
    };
    let hint = if kind == "JSON syntax error" {
        format!("{kind}: {hint}")
    } else {
        kind.to_string()
    };
    format!(
        "{hint} ({serde_text}); the text there: {}{}<<HERE{}{}",
        if start > 0 { "…" } else { "" },
        flat(&input[start..end]),
        flat(&input[end..after]),
        if after < input.len() { "…" } else { "" },
    )
}

/// The byte offset of serde's 1-based line and column (the last byte read).
fn offset(text: &str, line: usize, column: usize) -> usize {
    let start: usize = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum();
    (start + column).saturating_sub(1)
}

/// One key given twice in an object.
struct Duplicate {
    parent: String,
    start: usize,
    end: usize,
}

struct Span {
    start: usize,
    end: usize,
    pointer: String,
    /// A key: its place is its object (`parent`) and the key's own pointer.
    key: bool,
}

/// Where things are in the raw text: spans of values and keys by JSON
/// pointer, the keys of each object in input order (`Value` sorts them), and
/// keys given twice (`Value` keeps only the last).
struct Scan {
    spans: Vec<Span>,
    order: std::collections::HashMap<String, Vec<String>>,
    duplicates: Vec<Duplicate>,
}

/// What serde's position points at.
struct At {
    offset: usize,
    pointer: String,
    parent: String,
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

impl Scan {
    /// `text` is valid JSON (it parsed as a `Value`).
    fn new(text: &str) -> Self {
        let mut scan = Scan {
            spans: vec![],
            order: Default::default(),
            duplicates: vec![],
        };
        let bytes = text.as_bytes();
        let mut pos = 0;
        scan.value(bytes, &mut pos, String::new());
        scan
    }

    fn space(b: &[u8], pos: &mut usize) {
        while *pos < b.len() && b[*pos].is_ascii_whitespace() {
            *pos += 1;
        }
    }

    /// A string starting at `pos` (the quote); returns its decoded text.
    fn string(b: &[u8], pos: &mut usize) -> String {
        let start = *pos;
        *pos += 1;
        while *pos < b.len() && b[*pos] != b'"' {
            *pos += if b[*pos] == b'\\' { 2 } else { 1 };
        }
        *pos += 1;
        let raw = std::str::from_utf8(&b[start..(*pos).min(b.len())]).unwrap_or("\"\"");
        serde_json::from_str(raw).unwrap_or_default()
    }

    fn value(&mut self, b: &[u8], pos: &mut usize, pointer: String) {
        Self::space(b, pos);
        let start = *pos;
        match b.get(*pos) {
            Some(b'{') => {
                *pos += 1;
                let mut keys: Vec<String> = vec![];
                loop {
                    Self::space(b, pos);
                    if b.get(*pos) != Some(&b'"') {
                        *pos += 1; // `}` or (in an empty object) nothing else
                        break;
                    }
                    let key_start = *pos;
                    let key = Self::string(b, pos);
                    let child = format!("{pointer}/{}", escape(&key));
                    if keys.contains(&key) {
                        self.duplicates.push(Duplicate {
                            parent: pointer.clone(),
                            start: key_start,
                            end: *pos - 1,
                        });
                    } else {
                        keys.push(key);
                    }
                    self.spans.push(Span {
                        start: key_start,
                        end: *pos - 1,
                        pointer: child.clone(),
                        key: true,
                    });
                    Self::space(b, pos);
                    *pos += 1; // `:`
                    self.value(b, pos, child);
                    Self::space(b, pos);
                    if b.get(*pos) == Some(&b',') {
                        *pos += 1;
                    } else {
                        *pos += 1; // `}`
                        break;
                    }
                }
                self.order.insert(pointer.clone(), keys);
            }
            Some(b'[') => {
                *pos += 1;
                let mut i = 0;
                loop {
                    Self::space(b, pos);
                    if b.get(*pos) == Some(&b']') {
                        *pos += 1;
                        break;
                    }
                    self.value(b, pos, format!("{pointer}/{i}"));
                    i += 1;
                    Self::space(b, pos);
                    let c = b.get(*pos).copied();
                    *pos += 1;
                    if c != Some(b',') {
                        break;
                    }
                }
            }
            Some(b'"') => {
                Self::string(b, pos);
            }
            Some(_) => {
                while *pos < b.len()
                    && !matches!(b[*pos], b',' | b'}' | b']')
                    && !b[*pos].is_ascii_whitespace()
                {
                    *pos += 1;
                }
            }
            None => return,
        }
        self.spans.push(Span {
            start,
            end: pos.saturating_sub(1),
            pointer,
            key: false,
        });
    }

    /// The innermost value or key at `offset`.
    fn locate(&self, offset: usize) -> At {
        let best = self
            .spans
            .iter()
            .filter(|s| s.start <= offset && offset <= s.end)
            .min_by_key(|s| s.end - s.start);
        let pointer = best.map_or(String::new(), |s| s.pointer.clone());
        let parent = match best {
            Some(s) if s.key => pointer.rsplit_once('/').map_or("", |(p, _)| p).to_string(),
            _ => pointer.clone(),
        };
        At {
            offset,
            pointer,
            parent,
        }
    }
}

#[derive(Clone)]
pub(super) enum Seg {
    Key(String),
    Index(usize, Option<String>),
    /// An edit op: its index, its op name, and whether the input was a batch.
    Op(usize, Option<String>, bool),
}

fn pointer_of(path: &[Seg]) -> String {
    path.iter()
        .map(|s| match s {
            Seg::Key(k) => format!("/{}", escape(k)),
            Seg::Index(i, _) | Seg::Op(i, _, true) => format!("/{i}"),
            Seg::Op(_, _, false) => String::new(),
        })
        .collect()
}

fn label(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(clip)
}

/// The path to `pointer` in `value`, labelled as the walker labels it.
fn segs_for(pointer: &str, value: &Value, edit: bool) -> Vec<Seg> {
    let mut segs = vec![];
    let mut node = value;
    let mut parts: Vec<String> = pointer
        .split('/')
        .skip(1)
        .map(|p| p.replace("~1", "/").replace("~0", "~"))
        .collect();
    if edit {
        match node {
            Value::Array(items) if !parts.is_empty() => {
                let i: usize = parts.remove(0).parse().unwrap_or(0);
                node = items.get(i).unwrap_or(&Value::Null);
                segs.push(Seg::Op(i, label(node, "op"), true));
            }
            Value::Object(_) => segs.push(Seg::Op(0, label(node, "op"), false)),
            _ => {}
        }
    }
    for part in parts {
        match node {
            Value::Array(items) => {
                let i: usize = part.parse().unwrap_or(0);
                node = items.get(i).unwrap_or(&Value::Null);
                segs.push(Seg::Index(i, label(node, "id")));
            }
            _ => {
                node = node.get(&part).unwrap_or(&Value::Null);
                segs.push(Seg::Key(part));
            }
        }
    }
    segs
}

fn render(path: &[Seg]) -> String {
    let mut out = String::new();
    let mut fresh = true;
    for seg in path {
        match seg {
            Seg::Key(k) => {
                if !fresh {
                    out.push('.');
                }
                out.push_str(&clip(k));
                fresh = false;
            }
            Seg::Index(i, label) => {
                out.push_str(&format!("[{i}]"));
                fresh = false;
                if let Some(label) = label {
                    out.push_str(&format!(" ({label}): "));
                    fresh = true;
                }
            }
            Seg::Op(i, label, _) => {
                out.push_str(&format!("op {i}"));
                if let Some(label) = label {
                    out.push_str(&format!(" ({label})"));
                }
                out.push_str(": ");
                fresh = true;
            }
        }
    }
    out.trim_end_matches(": ").to_string()
}

/// `field`: the path, for "PATH must be ..." messages.
fn field(path: &[Seg]) -> String {
    let p = render(path);
    if p.is_empty() { "the input".into() } else { p }
}

/// The path as a prefix, for "PATH: unknown field ..." messages.
fn prefix(path: &[Seg]) -> String {
    let p = render(path);
    if p.is_empty() { p } else { format!("{p}: ") }
}

/// One violation of the schema.
struct Finding {
    pointer: String,
    text: String,
    /// A violation serde itself refuses (shape, type, enum, required or
    /// unknown field, an integer out of range), not one only the
    /// validators check.
    shape: bool,
}

struct Walk<'a> {
    defs: Option<&'a Map<String, Value>>,
    order: &'a Scan,
}

/// A number as the validators print it: integers as written, others as
/// Rust prints an `f64` (1.0 as 1).
fn number_text(v: &Value) -> String {
    match v.as_f64() {
        _ if v.is_i64() || v.is_u64() => v.to_string(),
        Some(x) => format!("{x}"),
        None => v.to_string(),
    }
}

/// What `schema` allows for a number, in the words the validators use.
fn allowed(s: &Value) -> Option<String> {
    let min = s.get("minimum").map(number_text);
    let max = s.get("maximum").map(number_text);
    let above = s.get("exclusiveMinimum").map(number_text);
    match (min, above, max) {
        (Some(a), _, Some(b)) => Some(format!("in {a}..={b}")),
        (_, Some(a), Some(b)) => Some(format!("above {a} and at most {b}")),
        (Some(a), _, None) => Some(format!("at least {a}")),
        (_, Some(a), None) => Some(format!("above {a}")),
        (None, None, Some(b)) => Some(format!("at most {b}")),
        _ => None,
    }
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64(),
        "null" => v.is_null(),
        _ => false,
    }
}

fn type_words(s: &Value) -> String {
    let t = s["type"].as_str().unwrap_or("value");
    let article = match t {
        "integer" | "array" | "object" => "an",
        _ => "a",
    };
    let mut words = format!("{article} {t}");
    if let Some(range) = allowed(s) {
        words.push_str(&format!(" {range}"));
    }
    words
}

fn list_values(values: &[Value]) -> String {
    values
        .iter()
        .map(|v| clip(&v.to_string()))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Walk<'_> {
    fn resolve<'s>(&'s self, s: &'s Value) -> &'s Value {
        match (s.get("$ref").and_then(Value::as_str), self.defs) {
            (Some(r), Some(defs)) => defs
                .get(r.trim_start_matches("#/$defs/"))
                .map_or(s, |d| self.resolve(d)),
            _ => s,
        }
    }

    /// Every finding, in input order.
    fn all(&self, schema: &Value, value: &Value, edit: bool) -> Vec<Finding> {
        let mut out = vec![];
        let mut path = vec![];
        if !edit {
            self.walk(schema, value, &mut path, &mut out);
            return out;
        }
        let root = self.resolve(&schema["oneOf"][0]);
        let op = |v: &Value| label(v, "op");
        match value {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    path.push(Seg::Op(i, op(item), true));
                    self.walk(root, item, &mut path, &mut out);
                    path.pop();
                }
            }
            Value::Object(_) => {
                path.push(Seg::Op(0, op(value), false));
                self.walk(root, value, &mut path, &mut out);
            }
            other => self.found(
                &mut out,
                &path,
                format!(
                    "the edit must be an op object or an array of 1..={} op objects, got {}",
                    crate::edit::MAX_EDITS,
                    kind(other)
                ),
                true,
            ),
        }
        out
    }

    fn found(&self, out: &mut Vec<Finding>, path: &[Seg], text: String, shape: bool) {
        out.push(Finding {
            pointer: pointer_of(path),
            text,
            shape,
        });
    }

    /// Every violation of `s` by `v` at `path`. Skips `pattern`: serde never
    /// refuses a string for its pattern, the validators do.
    fn walk(&self, s: &Value, v: &Value, path: &mut Vec<Seg>, out: &mut Vec<Finding>) {
        let s = self.resolve(s);
        if let Some(t) = s.get("type").and_then(Value::as_str)
            && !type_ok(t, v)
        {
            let text = format!("{} must be {}, got {}", field(path), type_words(s), kind(v));
            return self.found(out, path, text, true);
        }
        if let Some(c) = s.get("const")
            && !same(c, v)
        {
            let text = format!("{} must be {c}, got {}", field(path), kind(v));
            return self.found(out, path, text, false);
        }
        if let Some(Value::Array(values)) = s.get("enum")
            && !values.iter().any(|e| same(e, v))
        {
            let text = format!(
                "{}unknown variant {}; allowed: {}",
                prefix(path),
                clip(&v.to_string()),
                list_values(values)
            );
            return self.found(out, path, text, true);
        }
        if let Some(x) = v.as_f64() {
            let low = s
                .get("minimum")
                .and_then(Value::as_f64)
                .is_some_and(|m| x < m);
            let high = s
                .get("maximum")
                .and_then(Value::as_f64)
                .is_some_and(|m| x > m);
            let under = s
                .get("exclusiveMinimum")
                .and_then(Value::as_f64)
                .is_some_and(|m| x <= m);
            if low || high || under {
                let text = format!(
                    "{} must be {}, got {v}",
                    field(path),
                    allowed(s).unwrap_or_default()
                );
                // serde refuses an integer outside its type's range.
                return self.found(out, path, text, v.is_i64() || v.is_u64());
            }
        }
        if let Some(text) = v.as_str() {
            let n = text.chars().count();
            let min = s.get("minLength").and_then(Value::as_u64).unwrap_or(0) as usize;
            let max = s
                .get("maxLength")
                .and_then(Value::as_u64)
                .map(|m| m as usize);
            if n < min || max.is_some_and(|m| n > m) {
                let text = format!(
                    "{} must be {min}..={} characters, got {n}",
                    field(path),
                    max.map_or("".into(), |m| m.to_string())
                );
                self.found(out, path, text, false);
            }
        }
        if let Some(items) = v.as_array() {
            let min = s.get("minItems").and_then(Value::as_u64).unwrap_or(0) as usize;
            let max = s
                .get("maxItems")
                .and_then(Value::as_u64)
                .map(|m| m as usize);
            if let Some(item) = s.get("items") {
                for (i, x) in items.iter().enumerate() {
                    path.push(Seg::Index(i, label(x, "id")));
                    self.walk(item, x, path, out);
                    path.pop();
                }
            }
            if items.len() < min || max.is_some_and(|m| items.len() > m) {
                let text = format!(
                    "{}expected {min}..={} items, got {}",
                    prefix(path),
                    max.map_or("".into(), |m| m.to_string()),
                    items.len()
                );
                // A fixed-size array ([low, high]) is a shape serde checks.
                self.found(out, path, text, max == Some(min));
            }
        }
        if let Some(map) = v.as_object() {
            self.object(s, map, path, out);
        }
        if let Some(Value::Array(all)) = s.get("allOf") {
            for sub in all {
                self.walk(sub, v, path, out);
            }
        }
        if let Some(Value::Array(branches)) = s.get("oneOf") {
            self.one_of(branches, v, path, out);
        }
    }

    /// Fields in input order, then missing fields: the order serde meets them.
    fn object(
        &self,
        s: &Value,
        map: &Map<String, Value>,
        path: &mut Vec<Seg>,
        out: &mut Vec<Finding>,
    ) {
        let props = s.get("properties").and_then(Value::as_object);
        let here = pointer_of(path);
        let keys: Vec<&String> = match self.order.order.get(&here) {
            Some(order) => order.iter().filter(|k| map.contains_key(*k)).collect(),
            None => map.keys().collect(),
        };
        for k in keys {
            let x = &map[k];
            let sub = match (props.and_then(|p| p.get(k)), s.get("additionalProperties")) {
                (Some(sub), _) => Some(sub),
                (None, Some(Value::Bool(false))) => {
                    let names: Vec<&str> = props
                        .map(|p| p.keys().map(String::as_str).collect())
                        .unwrap_or_default();
                    path.push(Seg::Key(k.clone()));
                    let mut parent = path.clone();
                    parent.pop();
                    let text = format!(
                        "{}unknown field `{}`; allowed fields: {}",
                        prefix(&parent),
                        clip(k),
                        names.join(", ")
                    );
                    self.found(out, path, text, true);
                    path.pop();
                    continue;
                }
                (None, Some(extra)) if extra.is_object() => Some(extra),
                _ => None,
            };
            if let Some(sub) = sub {
                path.push(Seg::Key(k.clone()));
                self.walk(sub, x, path, out);
                path.pop();
            }
        }
        if let Some(Value::Array(required)) = s.get("required") {
            let names: Vec<&str> = required.iter().filter_map(Value::as_str).collect();
            for r in &names {
                if !map.contains_key(*r) {
                    let text = format!(
                        "{}missing field `{r}`; required: {}",
                        prefix(path),
                        names.join(", ")
                    );
                    self.found(out, path, text, true);
                }
            }
        }
        let n = map.len() as u64;
        let min = s.get("minProperties").and_then(Value::as_u64).unwrap_or(0);
        let max = s.get("maxProperties").and_then(Value::as_u64);
        if n < min || max.is_some_and(|m| n > m) {
            let text = format!(
                "{}expected {min}..={} entries, got {n}",
                prefix(path),
                max.map_or("".into(), |m| m.to_string())
            );
            self.found(out, path, text, false);
        }
    }

    /// Choose the branch by a property every branch fixes with `const` (the
    /// op, the param), else by type; report against that branch. A branch
    /// with a shape of its own, keeping no such property at all (`set`'s
    /// `values` form has no `param`), is tried instead by the one property
    /// only it declares; a wrong value for the key is only "unknown
    /// variant" when no such branch even has a place for the key (one that
    /// does falls through to the plain type-based choice below). Beside
    /// branches that fix the key with `const`, one may list several values
    /// for it in an `enum`.
    fn one_of(&self, branches: &[Value], v: &Value, path: &mut Vec<Seg>, out: &mut Vec<Finding>) {
        let resolved: Vec<&Value> = branches.iter().map(|b| self.resolve(b)).collect();
        let tag = |b: &Value, key: &str| {
            b.get("properties")
                .and_then(|p| p.get(key))
                .and_then(|p| p.get("const"))
                .cloned()
        };
        let tags = |b: &Value, key: &str| -> Vec<Value> {
            if let Some(c) = tag(b, key) {
                return vec![c];
            }
            let list = b.get("properties").and_then(|p| p.get(key)?.get("enum"));
            match list.and_then(Value::as_array) {
                Some(list) if resolved.iter().any(|b| tag(b, key).is_some()) => list.clone(),
                _ => vec![],
            }
        };
        if let Some(map) = v.as_object() {
            let keys = resolved[0].get("properties").and_then(Value::as_object);
            // Two passes: first a key every branch fixes to a distinct
            // const (the 0.6.1 rule — a fully-tagged `oneOf` always takes
            // this path, whatever else its branches happen to fix); only
            // if there is none, fall back to a key only some branches fix
            // (for a partially-tagged `oneOf`, left for the untagged
            // check below to decide whether the rest can still apply).
            let key = keys.and_then(|k| {
                let find = |require_all: bool| {
                    k.keys()
                        .find(|key| {
                            let all: Vec<_> = resolved.iter().map(|b| tags(b, key)).collect();
                            (!require_all || all.iter().all(|t| !t.is_empty()))
                                && dedup(all.concat()).len() > 1
                        })
                        .cloned()
                };
                find(true).or_else(|| find(false))
            });
            if let Some(key) = &key {
                let tagged: Vec<(usize, Value)> = resolved
                    .iter()
                    .enumerate()
                    .flat_map(|(i, b)| tags(b, key).into_iter().map(move |c| (i, c)))
                    .collect();
                let untagged: Vec<&Value> = resolved
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|(i, _)| !tagged.iter().any(|(j, _)| j == i))
                    .map(|(_, b)| b)
                    .collect();
                if let Some(got) = map.get(key) {
                    if let Some((i, _)) = tagged.iter().find(|(_, c)| same(c, got)) {
                        return self.walk(resolved[*i], v, path, out);
                    }
                    // An untagged branch that declares this key itself
                    // (without fixing it to a const) can still accept the
                    // value; only call it an unknown variant when no
                    // untagged branch even has a place for it.
                    let declared = untagged.iter().any(|b| {
                        b.get("properties")
                            .and_then(|p| p.get(key.as_str()))
                            .is_some()
                    });
                    if !declared {
                        let allowed: Vec<Value> = tagged.into_iter().map(|(_, c)| c).collect();
                        path.push(Seg::Key(key.clone()));
                        let text = format!(
                            "{}unknown variant {}; allowed: {}",
                            prefix(path),
                            clip(&got.to_string()),
                            list_values(&dedup(allowed))
                        );
                        self.found(out, path, text, true);
                        path.pop();
                        return;
                    }
                } else if untagged.is_empty() {
                    let allowed: Vec<Value> = tagged.into_iter().map(|(_, c)| c).collect();
                    let text = format!(
                        "{}missing field `{key}`; allowed values: {}",
                        prefix(path),
                        list_values(&dedup(allowed))
                    );
                    return self.found(out, path, text, true);
                } else if let [one] = untagged[..] {
                    // A property only `one` declares (not any tagged
                    // branch): present, even malformed, it still chooses
                    // `one` as before. Absent, neither alternative holds,
                    // so name both: the key every tagged branch fixes, and
                    // the one field `one` needs that they have no place
                    // for, with the same allowed-values list 0.6.1 gave a
                    // fully-tagged `oneOf` missing its key.
                    let tagged_branches: Vec<&Value> =
                        tagged.iter().map(|(i, _)| resolved[*i]).collect();
                    let own: Vec<&str> = one
                        .get("properties")
                        .and_then(Value::as_object)
                        .map(|p| {
                            p.keys()
                                .filter(|k| {
                                    !tagged_branches.iter().any(|b| {
                                        b.get("properties")
                                            .and_then(|tp| tp.get(k.as_str()))
                                            .is_some()
                                    })
                                })
                                .map(String::as_str)
                                .collect()
                        })
                        .unwrap_or_default();
                    if let [missing] = own[..]
                        && !own.iter().any(|k| map.contains_key(*k))
                    {
                        let allowed: Vec<Value> = tagged.into_iter().map(|(_, c)| c).collect();
                        let text = format!(
                            "{}missing field `{key}` or `{missing}`; allowed values: {}",
                            prefix(path),
                            list_values(&dedup(allowed))
                        );
                        return self.found(out, path, text, true);
                    }
                    return self.walk(one, v, path, out);
                }
            }
        }
        let fits: Vec<&Value> = resolved
            .iter()
            .copied()
            .filter(|b| {
                b.get("type")
                    .and_then(Value::as_str)
                    .is_none_or(|t| type_ok(t, v))
            })
            .collect();
        let words = |branches: &[&Value]| -> String {
            let words: Vec<Value> = branches
                .iter()
                .map(|b| match b.get("const") {
                    Some(c) => Value::String(c.to_string()),
                    None => Value::String(allowed(b).unwrap_or_else(|| type_words(b))),
                })
                .collect();
            dedup(words)
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" or ")
        };
        match fits.as_slice() {
            [] => {
                let types: Vec<Value> = resolved
                    .iter()
                    .filter_map(|b| b.get("type").cloned())
                    .collect();
                let types: Vec<String> = dedup(types)
                    .iter()
                    .filter_map(|t| {
                        t.as_str()
                            .map(|t| type_words(&serde_json::json!({"type": t})))
                    })
                    .collect();
                let allowed = words(&resolved);
                let types = types.join(" or ");
                let text = if allowed == types {
                    format!("{} must be {types}, got {}", field(path), kind(v))
                } else {
                    format!(
                        "{} must be {types}: {allowed}, got {}",
                        field(path),
                        kind(v)
                    )
                };
                self.found(out, path, text, true)
            }
            [one] => self.walk(one, v, path, out),
            many => {
                let mut trial = vec![];
                if many.iter().any(|b| {
                    trial.clear();
                    self.walk(b, v, &mut path.clone(), &mut trial);
                    trial.is_empty()
                }) {
                    return;
                }
                let text = format!(
                    "{} must be {}, got {}",
                    field(path),
                    words(many),
                    clip(&v.to_string())
                );
                self.found(out, path, text, false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// A syntax slip is called a syntax error, keeps serde's words and
    /// position, shows the text where the parser stopped, and names no op or
    /// field: in a tool with fields named `key`, "key must be a string" alone
    /// reads like a complaint about a field.
    #[test]
    fn a_syntax_error_says_so_and_names_no_op_or_field() {
        let slips = [
            // An op's closing brace missing.
            (
                r#"[{"op":"pattern","pattern":{"layer":"a","start":0,"end":4,"step":1,"key":36,"vel":90},{"op":"set","layer":"a","param":"tone","value":0.3}]"#,
                "an object key was expected here; a brace or bracket may be unclosed or misplaced",
            ),
            // Unclosed object and array at the end.
            (
                r#"{"op":"set","layer":"a","param":"tone","value":0.3"#,
                "the input ended before every object, array or string was closed",
            ),
            (
                r#"[{"op":"set","layer":"a","param":"tone","value":0.3}"#,
                "the input ended before every object, array or string was closed",
            ),
            // Trailing comma, in an object and in an array.
            (
                r#"{"op":"set","layer":"a","param":"tone","value":0.3,}"#,
                "a comma before a closing brace or bracket is not allowed",
            ),
            (
                r#"[{"op":"set","layer":"a","param":"tone","value":0.3},]"#,
                "a comma before a closing brace or bracket is not allowed",
            ),
            // Missing comma, between fields and between elements.
            (
                r#"{"op":"set" "layer":"a","param":"tone","value":0.3}"#,
                "a comma or a closing brace was expected here",
            ),
            (
                r#"[{"op":"set","layer":"a","param":"tone","value":0.3} {"op":"undo"}]"#,
                "a comma or a closing bracket was expected here",
            ),
            // Unquoted key, single quotes on a key and on a value.
            (
                r#"{op:"set","layer":"a","param":"tone","value":0.3}"#,
                "an object key was expected here",
            ),
            (r#"{'op':'set'}"#, "an object key was expected here"),
            (
                r#"{"op":'set'}"#,
                "strings need double quotes (not single quotes)",
            ),
            // One brace too many.
            (
                r#"{"op":"set","layer":"a","param":"tone","value":0.3}}"#,
                "more text after the end of the JSON value",
            ),
        ];
        for (input, hint) in slips {
            let error = serde_json::from_str::<serde_json::Value>(input).unwrap_err();
            assert!(error.is_syntax() || error.is_eof(), "{input}");
            for name in ["edit", "new", "project", "deliver"] {
                let text = super::explain(name, input, &error);
                assert!(text.starts_with("JSON syntax error: "), "{text}");
                assert!(text.contains(hint), "{input}: {text}");
                // serde's own words and position stay, word for word.
                assert!(text.contains(&error.to_string()), "{text}");
                // A typed parse that stopped elsewhere gets the same words.
                let other = serde_json::from_str::<u8>("\"x\"").unwrap_err();
                assert_eq!(super::explain(name, input, &other), text);
                assert!(text.contains("<<HERE"), "{text}");
                // Nothing that reads like an op or a field was wrong.
                assert!(!text.contains("op 0") && !text.contains("(set)"), "{text}");
            }
        }
        // A number beyond any float is valid syntax: said as such.
        let huge = r#"{"title":"t","bpm":1e400,"bars":1}"#;
        let error = serde_json::from_str::<serde_json::Value>(huge).unwrap_err();
        let text = super::explain("new", huge, &error);
        assert!(text.starts_with("a number is too large to read"), "{text}");
        assert!(
            !text.contains("JSON syntax error") && text.contains("number out of range"),
            "{text}"
        );
        // The excerpt is cut on character boundaries and kept on one line.
        let wide = format!("{{\"title\":\"{}\"\n,\n}}", "é".repeat(60));
        let error = serde_json::from_str::<serde_json::Value>(&wide).unwrap_err();
        let text = super::explain("new", &wide, &error);
        assert!(
            text.starts_with("JSON syntax error: ") && !text.contains('\n'),
            "{text}"
        );
    }

    use super::*;

    /// `set`'s own `oneOf` (`src/schema.rs`, the `set` op) is the only
    /// partially-tagged group in the schema: its single untagged branch
    /// (`values`) declares no `param` property at all, so a `param` that
    /// matches no tagged branch is unaffected by `one_of`'s narrowing and
    /// still reads exactly as 0.6.1 did.
    #[test]
    fn set_param_unknown_variant_text_is_unchanged_from_0_6_1() {
        let dummy = serde_json::from_str::<u8>("\"t\"").unwrap_err();
        let text = explain(
            "edit",
            r#"{"op":"set","layer":"pad","param":"bogus","value":1}"#,
            &dummy,
        );
        assert!(
            text.ends_with(
                "op 0 (set): param: unknown variant \"bogus\"; allowed: \"gain\", \"gain_db\", \"pan\", \"width\", \"bass_mono_hz\", \"tone\", \"space\", \"mute\", \"voice\", \"lfo_hz\", \"lfo_depth\", \"lfo_target\", \"lfo_wave\", \"detune_cents\", \"drive\", \"attack_ms\", \"release_ms\", \"thickness\", \"pwm\", \"cutoff_hz\", \"resonance\", \"pulse_width\", \"filter_mode\", \"osc_wave\", \"lfo2_hz\", \"lfo2_depth\", \"lfo2_wave\", \"lfo2_target\", \"noise\", \"strike\", \"damping\", \"decay_ms\", \"tune_semitones\", \"body\", \"sweep_semitones\", \"sweep_ms\", \"delay_send\", \"room_send\", \"chorus_send\", \"delay_ms\", \"delay_feedback\", \"delay_hz\", \"room_decay\", \"room_damping\", \"eq_db\", \"eq_hz\", \"eq_q\", \"comp_mix\", \"threshold_db\", \"ratio\", \"comp_attack_ms\", \"comp_release_ms\", \"makeup_db\", \"color\", \"pitch_semitones\", \"noise_lowpass_hz\", \"noise_highpass_hz\", \"mod_ratio\", \"am_depth\", \"ring_mix\", \"fm_index\", \"crush\", \"fold\", \"hard_clip\", \"ping_pong\", \"delay_sync_beats\", \"noise_resonance\", \"low_pass_hz\", \"high_pass_hz\", \"pass_resonance\", \"dry\", \"delay_level\", \"room_level\", \"lfo_sync_beats\", \"vowel_sound\", \"vowel_mix\""
            ),
            "{text}"
        );
    }

    /// `set` with neither `param` nor `values`: the key is absent, and
    /// `values` (the single untagged branch's own field) is absent too, so
    /// `one_of` names both alternatives, as 0.6.1 named `param` alone.
    #[test]
    fn set_with_neither_param_nor_values_names_both_alternatives() {
        let dummy = serde_json::from_str::<u8>("\"t\"").unwrap_err();
        let text = explain("edit", r#"{"op":"set","layer":"pad"}"#, &dummy);
        assert!(
            text.ends_with(
                "op 0 (set): missing field `param` or `values`; allowed values: \"gain\", \"gain_db\", \"pan\", \"width\", \"bass_mono_hz\", \"tone\", \"space\", \"mute\", \"voice\", \"lfo_hz\", \"lfo_depth\", \"lfo_target\", \"lfo_wave\", \"detune_cents\", \"drive\", \"attack_ms\", \"release_ms\", \"thickness\", \"pwm\", \"cutoff_hz\", \"resonance\", \"pulse_width\", \"filter_mode\", \"osc_wave\", \"lfo2_hz\", \"lfo2_depth\", \"lfo2_wave\", \"lfo2_target\", \"noise\", \"strike\", \"damping\", \"decay_ms\", \"tune_semitones\", \"body\", \"sweep_semitones\", \"sweep_ms\", \"delay_send\", \"room_send\", \"chorus_send\", \"delay_ms\", \"delay_feedback\", \"delay_hz\", \"room_decay\", \"room_damping\", \"eq_db\", \"eq_hz\", \"eq_q\", \"comp_mix\", \"threshold_db\", \"ratio\", \"comp_attack_ms\", \"comp_release_ms\", \"makeup_db\", \"color\", \"pitch_semitones\", \"noise_lowpass_hz\", \"noise_highpass_hz\", \"mod_ratio\", \"am_depth\", \"ring_mix\", \"fm_index\", \"crush\", \"fold\", \"hard_clip\", \"ping_pong\", \"delay_sync_beats\", \"noise_resonance\", \"low_pass_hz\", \"high_pass_hz\", \"pass_resonance\", \"dry\", \"delay_level\", \"room_level\", \"lfo_sync_beats\", \"vowel_sound\", \"vowel_mix\""
            ),
            "{text}"
        );
    }

    /// A malformed `values` (wrong type): the single untagged branch is
    /// walked and reports the type mismatch on `values` itself.
    #[test]
    fn set_with_malformed_values_names_values() {
        let dummy = serde_json::from_str::<u8>("\"t\"").unwrap_err();
        let text = explain(
            "edit",
            r#"{"op":"set","layer":"pad","values":"nope"}"#,
            &dummy,
        );
        assert!(
            text.ends_with("op 0 (set): values must be an object, got string \"nope\""),
            "{text}"
        );
    }

    /// `one_of`'s branch choice, directly: a key present but matching no
    /// tagged branch is only "unknown variant" when no untagged branch has
    /// a place for it; one that does (even without fixing it to a const) is
    /// tried instead, so a value it accepts is not refused at all.
    #[test]
    fn one_of_only_calls_a_key_unknown_when_no_untagged_branch_declares_it() {
        use serde_json::json;
        let walk = |text: &str| Walk {
            defs: None,
            order: Box::leak(Box::new(Scan::new(text))),
        };
        let tagged_only = [
            json!({"type":"object","properties":{"op":{"const":"a"},"x":{"type":"number"}},"required":["op"]}),
            json!({"type":"object","properties":{"op":{"const":"b"},"y":{"type":"string"}},"required":["op"]}),
        ];
        let with_untagged = [
            tagged_only[0].clone(),
            tagged_only[1].clone(),
            json!({"type":"object","properties":{"op":{"type":"string"}}}),
        ];
        fn texts(out: &[Finding]) -> Vec<&str> {
            out.iter().map(|f| f.text.as_str()).collect()
        }
        // Matching branch: walked normally regardless of the other branches.
        let a = json!({"op":"a","x":"not a number"});
        let mut out = vec![];
        walk(&a.to_string()).one_of(&tagged_only, &a, &mut vec![], &mut out);
        assert_eq!(out.len(), 1, "{:?}", texts(&out));
        assert!(
            out[0].text.contains("x must be a number"),
            "{:?}",
            texts(&out)
        );
        // No untagged branch declares `op`: unmatched is still "unknown variant".
        let c = json!({"op":"c"});
        let mut out = vec![];
        walk(&c.to_string()).one_of(&tagged_only, &c, &mut vec![], &mut out);
        assert_eq!(out.len(), 1, "{:?}", texts(&out));
        assert!(
            out[0]
                .text
                .contains("op: unknown variant \"c\"; allowed: \"a\", \"b\""),
            "{:?}",
            texts(&out)
        );
        // An untagged branch that declares `op` (without a const) is tried
        // instead; it accepts any string, so the value is not refused.
        let mut out = vec![];
        walk(&c.to_string()).one_of(&with_untagged, &c, &mut vec![], &mut out);
        assert!(out.is_empty(), "{:?}", texts(&out));
    }

    /// Every branch fixes `op`, but only two of the three also fix an
    /// alphabetically earlier property (`kind`) to distinct consts. `op`
    /// (fixed by all of them) must still be the key used to dispatch,
    /// whatever else a key search finds first; without the two-pass
    /// search this fails, since plain iteration order would try `kind`
    /// before `op` and wrongly call it the discriminator.
    #[test]
    fn one_of_prefers_a_key_every_branch_fixes_over_an_earlier_partial_one() {
        use serde_json::json;
        let walk = |text: &str| Walk {
            defs: None,
            order: Box::leak(Box::new(Scan::new(text))),
        };
        let branches = [
            json!({"type":"object","properties":{"kind":{"const":"x"},"op":{"const":"a"},"n":{"type":"number"}},"required":["op"]}),
            json!({"type":"object","properties":{"kind":{"const":"y"},"op":{"const":"b"}},"required":["op"]}),
            json!({"type":"object","properties":{"op":{"const":"c"}},"required":["op"]}),
        ];
        fn texts(out: &[Finding]) -> Vec<&str> {
            out.iter().map(|f| f.text.as_str()).collect()
        }
        // Matches the first branch by `op`; its own finding (on `n`) is
        // reported, not anything about `kind`.
        let a = json!({"op":"a","kind":"x","n":"not a number"});
        let mut out = vec![];
        walk(&a.to_string()).one_of(&branches, &a, &mut vec![], &mut out);
        assert_eq!(out.len(), 1, "{:?}", texts(&out));
        assert!(
            out[0].text.contains("n must be a number"),
            "{:?}",
            texts(&out)
        );
        // An unknown `op` is reported against `op`, listing every `op`,
        // not against `kind` (which the third branch does not even have).
        let unknown = json!({"op":"z","kind":"x"});
        let mut out = vec![];
        walk(&unknown.to_string()).one_of(&branches, &unknown, &mut vec![], &mut out);
        assert_eq!(out.len(), 1, "{:?}", texts(&out));
        assert!(
            out[0]
                .text
                .contains("op: unknown variant \"z\"; allowed: \"a\", \"b\", \"c\""),
            "{:?}",
            texts(&out)
        );
    }

    /// A `oneOf` tagged by `param` like `set`'s, with one untagged branch
    /// that declares its own exclusive field (`values`): absent along with
    /// `param`, both alternatives are named; present, even malformed, the
    /// untagged branch is walked as before. A fully tagged `oneOf` (no
    /// untagged branch) keeps naming only its key, unaffected.
    #[test]
    fn one_of_combines_both_alternatives_when_the_untagged_branch_also_lacks_its_own_field() {
        use serde_json::json;
        let walk = |text: &str| Walk {
            defs: None,
            order: Box::leak(Box::new(Scan::new(text))),
        };
        fn texts(out: &[Finding]) -> Vec<&str> {
            out.iter().map(|f| f.text.as_str()).collect()
        }
        let branches = [
            json!({"type":"object","properties":{"param":{"const":"a"}},"required":["param"]}),
            json!({"type":"object","properties":{"param":{"const":"b"}},"required":["param"]}),
            json!({"type":"object","properties":{"values":{"type":"string"}},"required":["values"]}),
        ];
        let neither = json!({});
        let mut out = vec![];
        walk(&neither.to_string()).one_of(&branches, &neither, &mut vec![], &mut out);
        assert_eq!(out.len(), 1, "{:?}", texts(&out));
        assert_eq!(
            out[0].text,
            "missing field `param` or `values`; allowed values: \"a\", \"b\""
        );
        let present = json!({"values": 5});
        let mut out = vec![];
        walk(&present.to_string()).one_of(&branches, &present, &mut vec![], &mut out);
        assert_eq!(out.len(), 1, "{:?}", texts(&out));
        assert!(
            out[0].text.contains("values must be a string"),
            "{:?}",
            texts(&out)
        );
        let tagged_only = [branches[0].clone(), branches[1].clone()];
        let mut out = vec![];
        walk(&neither.to_string()).one_of(&tagged_only, &neither, &mut vec![], &mut out);
        assert_eq!(out.len(), 1, "{:?}", texts(&out));
        assert_eq!(
            out[0].text,
            "missing field `param`; allowed values: \"a\", \"b\""
        );
    }

    #[test]
    fn the_scan_knows_input_order_spans_and_duplicates() {
        let text = r#"{"b": [1, {"id": "x", "z": 2, "a": 3}], "a": "q", "b": 4}"#;
        let scan = Scan::new(text);
        assert_eq!(scan.order[""], ["b", "a"]);
        assert_eq!(scan.order["/b/1"], ["id", "z", "a"]);
        assert_eq!(scan.duplicates.len(), 1);
        assert_eq!(scan.duplicates[0].parent, "");
        let at = scan.locate(text.find("\"q\"").unwrap() + 2);
        assert_eq!((at.pointer.as_str(), at.parent.as_str()), ("/a", "/a"));
        let at = scan.locate(text.find("\"z\"").unwrap() + 1);
        assert_eq!(
            (at.pointer.as_str(), at.parent.as_str()),
            ("/b/1/z", "/b/1")
        );
        assert_eq!(offset("ab\ncd", 2, 1), 3);
    }

    /// When serde's position has no finding, serde's words come first and
    /// the finding is only a note, without a position.
    #[test]
    fn an_untied_finding_is_a_note_after_serdes_words() {
        let input = r#"{"title":"t","bpm":"x","beats":8,"layers":[{"id":"a","voice":"pad"}]}"#;
        // An error whose position is the title's value, where nothing is wrong.
        let error = serde_json::from_str::<u8>(r#"    "t""#).unwrap_err();
        let text = explain("new", input, &error);
        assert!(text.starts_with(&error.to_string()), "{text}");
        assert!(
            text.ends_with("; also: bpm must be a number in 30..=300, got string \"x\""),
            "{text}"
        );
        // Not JSON: a syntax error, with serde's own words inside.
        let error = serde_json::from_str::<Value>("{").unwrap_err();
        let text = explain("new", "{", &error);
        assert!(
            text.starts_with("JSON syntax error: ") && text.contains(&error.to_string()),
            "{text}"
        );
    }

    /// One wrong element of a list says so once, not once per branch.
    #[test]
    fn a_wrong_op_type_is_said_once() {
        let input = r#"[{"op":"tempo","bpm":100}, 5]"#;
        let error = serde_json::from_str::<Vec<std::collections::HashMap<String, Value>>>(input)
            .unwrap_err();
        let text = explain("edit", input, &error);
        assert!(
            text.starts_with("op 1 must be an object, got number 5"),
            "{text}"
        );
        assert_eq!(text.matches("object").count(), 1, "{text}");
    }
}
