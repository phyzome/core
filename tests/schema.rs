//! The schema tells the truth: for every field of every input `schema`
//! describes, generated wrong values (wrong type, null, out of range, unknown
//! enum value, pattern and length violations, unknown and missing fields),
//! boundary values and probes of open bounds are judged by a validator for
//! the schema's keyword subset and by the binary, which must agree. Every
//! fixture comes from the binary itself (`schema` examples, `new`, `edit`,
//! and the test scores in tests/scores, which the binary wrote), and no other
//! language is needed.
//!
//! With `PHYZOME_SCHEMA_DUMP=FILE` the cases and both verdicts are written to
//! FILE, for a check against a second, independent validator.
//!
//! What runs where: every case runs in a release build (`cargo test
//! --release`). A debug build skips only the cases a
//! rendering command (`preview`, `audition`, `deliver`, `fit FILE`) would
//! accept, because each of those synthesizes the fixture and a debug build of
//! the synthesizer is slow; their refusals, and every case of every other
//! input, still run. `PHYZOME_SCHEMA_RENDER=1` runs the rendering cases in a
//! debug build too.
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, atomic::AtomicUsize, atomic::Ordering},
};

// ---------------------------------------------------------------- the binary

struct Bin {
    cache: PathBuf,
}

impl Bin {
    /// (accepted, stdout or error text).
    fn run(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phyzome"));
        cmd.current_dir(dir).env("PHYZOME_CACHE_DIR", &self.cache);
        for var in [
            "PHYZOME_CACHE",
            "PHYZOME_CACHE_LOG",
            "PHYZOME_CACHE_MAX_BYTES",
        ] {
            cmd.env_remove(var);
        }
        let out = cmd.args(args).output().unwrap();
        if out.status.success() {
            return (true, String::from_utf8_lossy(&out.stdout).into_owned());
        }
        assert!(out.stdout.is_empty(), "{args:?}: failed with stdout");
        let err: Value = serde_json::from_slice(&out.stderr).unwrap_or_else(|_| {
            panic!(
                "{args:?}: stderr is not one JSON error: {}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        assert_eq!(err["ok"], false);
        (false, err["error"].as_str().unwrap().to_string())
    }

    fn ok(&self, dir: &Path, args: &[&str]) -> Value {
        let (ok, text) = self.run(dir, args);
        assert!(ok, "{args:?}: {text}");
        serde_json::from_str(&text).unwrap()
    }
}

// ---------------------------------------------------------------- the validator

/// A character class (inclusive ranges) and how many times it may repeat.
type Atom = (Vec<(char, char)>, usize, usize);

/// `^`, then character classes or literals, each with an optional `{m,n}`,
/// then `$`: the only pattern form the schema uses (see its notes).
fn pattern_ok(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    assert!(
        p.first() == Some(&'^') && p.last() == Some(&'$'),
        "{pattern}"
    );
    let mut atoms: Vec<Atom> = vec![];
    let mut i = 1;
    while i < p.len() - 1 {
        let mut class = vec![];
        if p[i] == '[' {
            i += 1;
            while p[i] != ']' {
                if p[i + 1] == '-' && p[i + 2] != ']' {
                    class.push((p[i], p[i + 2]));
                    i += 3;
                } else {
                    class.push((p[i], p[i]));
                    i += 1;
                }
            }
        } else {
            class.push((p[i], p[i]));
        }
        i += 1;
        let (mut lo, mut hi) = (1, 1);
        if p.get(i) == Some(&'{') {
            let close = i + p[i..].iter().position(|c| *c == '}').unwrap();
            let body: String = p[i + 1..close].iter().collect();
            let (a, b) = body.split_once(',').unwrap_or((&body, &body));
            (lo, hi) = (a.parse().unwrap(), b.parse().unwrap());
            i = close + 1;
        }
        atoms.push((class, lo, hi));
    }
    fn go(atoms: &[Atom], t: &[char]) -> bool {
        let Some(((class, lo, hi), rest)) = atoms.split_first() else {
            return t.is_empty();
        };
        let fits = t
            .iter()
            .take_while(|c| class.iter().any(|(a, b)| (*a..=*b).contains(c)))
            .count();
        (*lo..=(*hi).min(fits)).rev().any(|n| go(rest, &t[n..]))
    }
    let t: Vec<char> = text.chars().collect();
    go(&atoms, &t)
}

fn is_int(v: &Value) -> bool {
    v.is_i64() || v.is_u64()
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "number" => v.is_number(),
        // PHYZOME reads integers only as integer literals (see the notes).
        "integer" => is_int(v),
        _ => v.is_null(),
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

struct Schema<'a> {
    doc: &'a Value,
}

impl<'a> Schema<'a> {
    fn target(&self, s: &'a Value) -> &'a Value {
        let name = s["$ref"].as_str().unwrap().rsplit('/').next().unwrap();
        &self.doc["$defs"][name]
    }

    fn valid(&self, v: &Value, s: &'a Value) -> bool {
        let f = |k: &str| s.get(k).and_then(Value::as_f64);
        let u = |k: &str| s.get(k).and_then(Value::as_u64).map(|n| n as usize);
        if s.get("$ref").is_some() && !self.valid(v, self.target(s)) {
            return false;
        }
        if s.get("type")
            .is_some_and(|t| !type_ok(t.as_str().unwrap(), v))
        {
            return false;
        }
        if s.get("const").is_some_and(|c| !same(c, v)) {
            return false;
        }
        if let Some(Value::Array(e)) = s.get("enum")
            && !e.iter().any(|e| same(e, v))
        {
            return false;
        }
        if let Some(x) = v.as_f64()
            && (f("minimum").is_some_and(|m| x < m)
                || f("maximum").is_some_and(|m| x > m)
                || f("exclusiveMinimum").is_some_and(|m| x <= m))
        {
            return false;
        }
        if let Some(t) = v.as_str() {
            let n = t.chars().count();
            if n < u("minLength").unwrap_or(0)
                || u("maxLength").is_some_and(|m| n > m)
                || s.get("pattern")
                    .is_some_and(|p| !pattern_ok(p.as_str().unwrap(), t))
            {
                return false;
            }
        }
        if let Some(items) = v.as_array() {
            if items.len() < u("minItems").unwrap_or(0)
                || u("maxItems").is_some_and(|m| items.len() > m)
            {
                return false;
            }
            let prefix = s.get("prefixItems").and_then(Value::as_array);
            let fixed = prefix.map_or(0, Vec::len);
            if let Some(prefix) = prefix
                && !items.iter().zip(prefix).all(|(x, p)| self.valid(x, p))
            {
                return false;
            }
            match s.get("items") {
                // A positional tuple (used with `prefixItems`): no item
                // beyond the fixed ones is allowed.
                Some(Value::Bool(false)) if items.len() > fixed => return false,
                Some(Value::Bool(_)) => {}
                Some(item)
                    if !items[fixed.min(items.len())..]
                        .iter()
                        .all(|x| self.valid(x, item)) =>
                {
                    return false;
                }
                _ => {}
            }
            if s.get("uniqueItems") == Some(&Value::Bool(true)) {
                for (i, x) in items.iter().enumerate() {
                    if items[..i].iter().any(|y| same(x, y)) {
                        return false;
                    }
                }
            }
        }
        if let Some(map) = v.as_object() {
            if s.get("required")
                .and_then(Value::as_array)
                .is_some_and(|r| r.iter().any(|k| !map.contains_key(k.as_str().unwrap())))
            {
                return false;
            }
            if map.len() < u("minProperties").unwrap_or(0)
                || u("maxProperties").is_some_and(|m| map.len() > m)
            {
                return false;
            }
            for (k, x) in map {
                match (
                    s.get("properties").and_then(|p| p.get(k)),
                    s.get("additionalProperties"),
                ) {
                    (Some(sub), _) if !self.valid(x, sub) => return false,
                    (Some(_), _) => {}
                    (None, Some(Value::Bool(false))) => return false,
                    (None, Some(extra)) if extra.is_object() && !self.valid(x, extra) => {
                        return false;
                    }
                    _ => {}
                }
            }
        }
        if let Some(Value::Array(all)) = s.get("allOf")
            && !all.iter().all(|sub| self.valid(v, sub))
        {
            return false;
        }
        if let Some(Value::Array(one)) = s.get("oneOf")
            && one.iter().filter(|sub| self.valid(v, sub)).count() != 1
        {
            return false;
        }
        if let Some(not) = s.get("not")
            && self.valid(v, not)
        {
            return false;
        }
        true
    }

    /// s with its `$ref` target and `allOf` members, flattened.
    fn parts(&self, s: &'a Value) -> Vec<&'a Value> {
        let mut out = vec![s];
        if s.get("$ref").is_some() {
            out.extend(self.parts(self.target(s)));
        }
        for sub in s
            .get("allOf")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            out.extend(self.parts(sub));
        }
        out
    }

    /// The JSON types `s` accepts; `None` for any.
    fn types(&self, s: &'a Value) -> Option<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        let mut constrained = false;
        for p in self.parts(s) {
            if let Some(t) = p.get("type").and_then(Value::as_str) {
                return Some([t.to_string()].into());
            }
            if let Some(c) = p.get("const") {
                constrained = true;
                found.insert(json_type(c).to_string());
            }
            if let Some(Value::Array(branches)) = p.get("oneOf") {
                constrained = true;
                for b in branches {
                    found.extend(self.types(b)?);
                }
            }
        }
        constrained.then_some(found)
    }
}

fn json_type(v: &Value) -> &'static str {
    match v {
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::Null => "null",
    }
}

// ---------------------------------------------------------------- the generator

#[derive(Clone, Debug, PartialEq)]
enum P {
    K(String),
    I(usize),
}

#[derive(Clone, Debug)]
struct Mutation {
    path: Vec<P>,
    /// `None`: delete the field.
    value: Option<Value>,
    kind: &'static str,
    /// What the generator meant: "reject", "accept" or "probe".
    intent: &'static str,
    /// The field carries a `cross-field:` note.
    excused: bool,
    facts: Map<String, Value>,
}

fn cross(ctx: &[&Value]) -> bool {
    ctx.iter().any(|s| {
        s.get("$comment")
            .and_then(Value::as_str)
            .is_some_and(|c| c.starts_with("cross-field"))
    })
}

struct Generator<'a> {
    s: &'a Schema<'a>,
    out: Vec<Mutation>,
    seen: BTreeSet<String>,
}

const FACTS: [&str; 11] = [
    "type",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "enum",
    "const",
    "pattern",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
];

impl<'a> Generator<'a> {
    fn add(
        &mut self,
        path: &[P],
        value: Option<Value>,
        kind: &'static str,
        intent: &'static str,
        ctx: &[&Value],
        facts: &Map<String, Value>,
    ) {
        let key = format!("{path:?}|{kind}|{value:?}");
        if self.seen.insert(key) {
            self.out.push(Mutation {
                path: path.to_vec(),
                value,
                kind,
                intent,
                excused: cross(ctx),
                facts: facts.clone(),
            });
        }
    }

    fn facts(parts: &[&Value]) -> Map<String, Value> {
        let mut f = Map::new();
        for p in parts {
            for k in FACTS {
                if let Some(v) = p.get(k) {
                    f.entry(k).or_insert_with(|| v.clone());
                }
            }
        }
        f
    }

    fn wrong_types(&mut self, s: &'a Value, path: &[P], ctx: &[&'a Value], f: &Map<String, Value>) {
        let allowed = self.s.types(s);
        let whole = if ctx.is_empty() || matches!(path.last(), Some(P::I(_))) {
            s
        } else {
            ctx[0]
        };
        let mut f = f.clone();
        let types: Vec<Value> = self
            .s
            .types(whole)
            .unwrap_or_default()
            .into_iter()
            .map(Value::from)
            .collect();
        f.insert("types".into(), Value::Array(types));
        self.add(path, Some(Value::Null), "null", "reject", ctx, &f);
        if let Some(allowed) = &allowed {
            for (t, v) in [
                ("string", json!("x")),
                ("number", json!(1.5)),
                ("boolean", json!(true)),
                ("array", json!([])),
                ("object", json!({})),
            ] {
                if !allowed.contains(t) {
                    self.add(path, Some(v), "type", "reject", ctx, &f);
                    break;
                }
            }
            if allowed.contains("integer") {
                self.add(path, Some(json!(1.5)), "type", "reject", ctx, &f);
            }
        }
    }

    fn scalar(&mut self, s: &'a Value, path: &[P], ctx: &[&'a Value], present: bool) {
        let parts = self.s.parts(s);
        let f = Self::facts(&parts);
        let t = f.get("type").and_then(Value::as_str).unwrap_or("");
        let integer = t == "integer";
        let (lo, hi, above) = (
            f.get("minimum").and_then(Value::as_f64),
            f.get("maximum").and_then(Value::as_f64),
            f.get("exclusiveMinimum").and_then(Value::as_f64),
        );
        let num = |x: f64| if integer { json!(x as i64) } else { json!(x) };
        if t == "number" || t == "integer" {
            let far = 1e9;
            if lo.is_none() && above.is_none() {
                self.add(path, Some(num(-far)), "probe", "probe", ctx, &f);
            }
            if hi.is_none() {
                self.add(path, Some(num(far)), "probe", "probe", ctx, &f);
            }
            let span = match (lo, hi) {
                (Some(a), Some(b)) => b - a,
                _ => 1.,
            };
            let step = if integer {
                1.
            } else {
                (span.abs() * 0.01).max(1e-3)
            };
            if let Some(lo) = lo {
                self.add(path, Some(num(lo - step)), "range", "reject", ctx, &f);
                if present {
                    self.add(
                        path,
                        Some(f["minimum"].clone()),
                        "boundary",
                        "accept",
                        ctx,
                        &f,
                    );
                }
            }
            if let Some(hi) = hi {
                // Above an integer's maximum, as an integer (u64::MAX + 1 is not one).
                let up = if integer && hi >= u64::MAX as f64 {
                    json!(1e20)
                } else {
                    num(hi + step)
                };
                self.add(path, Some(up), "range", "reject", ctx, &f);
                if present {
                    self.add(
                        path,
                        Some(f["maximum"].clone()),
                        "boundary",
                        "accept",
                        ctx,
                        &f,
                    );
                }
            }
            if let Some(above) = above {
                self.add(path, Some(num(above)), "range", "reject", ctx, &f);
            }
        }
        if let Some(Value::Array(values)) = f.get("enum").cloned() {
            let bad = if values.iter().all(Value::is_number) {
                json!(3)
            } else {
                json!("zz_unknown")
            };
            self.add(path, Some(bad), "enum", "reject", ctx, &f);
            if present {
                for e in values {
                    self.add(path, Some(e), "boundary", "accept", ctx, &f);
                }
            }
        }
        if let Some(c) = f.get("const").cloned() {
            let bad = match c.as_f64() {
                Some(x) => json!(x + 1.),
                None => json!("zz_unknown"),
            };
            self.add(path, Some(bad), "const", "reject", ctx, &f);
        }
        if t == "string" {
            if f.contains_key("pattern") {
                self.add(path, Some(json!("Zz-Bad!")), "pattern", "reject", ctx, &f);
            }
            if f.get("minLength").and_then(Value::as_u64).unwrap_or(0) > 0 {
                self.add(path, Some(json!("")), "length", "reject", ctx, &f);
            }
            if let Some(max) = f.get("maxLength").and_then(Value::as_u64) {
                self.add(
                    path,
                    Some(json!("a".repeat(max as usize + 1))),
                    "length",
                    "reject",
                    ctx,
                    &f,
                );
                if present && !f.contains_key("pattern") {
                    self.add(
                        path,
                        Some(json!("a".repeat(max as usize))),
                        "boundary",
                        "accept",
                        ctx,
                        &f,
                    );
                }
            }
        }
        self.wrong_types(s, path, ctx, &f);
    }

    fn walk(&mut self, s: &'a Value, v: &Value, path: &[P], ctx: &[&'a Value]) {
        let parts = self.s.parts(s);
        let mut ctx = ctx.to_vec();
        ctx.extend(&parts);
        let f = Self::facts(&parts);
        if !v.is_object() && !v.is_array() {
            self.scalar(s, path, &ctx, true);
        } else {
            self.wrong_types(s, path, &ctx, &f);
        }
        if let Some(items) = v.as_array() {
            let lo = f.get("minItems").and_then(Value::as_u64).unwrap_or(0) as usize;
            if lo > 0 {
                self.add(
                    path,
                    Some(json!(items[..lo - 1])),
                    "items",
                    "reject",
                    &ctx,
                    &f,
                );
            }
            if let Some(hi) = f.get("maxItems").and_then(Value::as_u64)
                && !items.is_empty()
                && hi <= 9000
            {
                let mut more = items.clone();
                more.resize(hi as usize + 1, items.last().unwrap().clone());
                self.add(path, Some(json!(more)), "items", "reject", &ctx, &f);
            }
            if let Some(item) = parts.iter().find_map(|p| p.get("items"))
                && !matches!(item, Value::Bool(_))
            {
                for (i, x) in items.iter().enumerate() {
                    if i > 0 && !x.is_object() && !x.is_array() {
                        break;
                    }
                    let mut p = path.to_vec();
                    p.push(P::I(i));
                    self.walk(item, x, &p, &ctx);
                }
            }
            // A positional tuple (`prefixItems`, closed with `items: false`,
            // as a `notes` row): each slot has its own schema, so walk it
            // like any other fixed field, by its own index.
            if let Some(prefix) = parts
                .iter()
                .find_map(|p| p.get("prefixItems"))
                .and_then(Value::as_array)
            {
                for (i, (sub, x)) in prefix.iter().zip(items).enumerate() {
                    let mut p = path.to_vec();
                    p.push(P::I(i));
                    self.walk(sub, x, &p, &ctx);
                }
            }
        }
        if let Some(map) = v.as_object() {
            self.object(&parts, map, path, &ctx);
        }
        for p in &parts {
            if let Some(Value::Array(branches)) = p.get("oneOf") {
                let fit: Vec<&'a Value> = branches.iter().filter(|b| self.s.valid(v, b)).collect();
                if let [one] = fit[..] {
                    self.walk(one, v, path, &ctx);
                }
            }
        }
    }

    fn object(
        &mut self,
        parts: &[&'a Value],
        v: &Map<String, Value>,
        path: &[P],
        ctx: &[&'a Value],
    ) {
        let mut props: Vec<(&'a String, Vec<&'a Value>)> = vec![];
        let mut required: Vec<&'a str> = vec![];
        let (mut closed, mut extra_schema) = (false, None);
        for p in parts {
            for (k, sub) in p
                .get("properties")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                match props.iter_mut().find(|(n, _)| *n == k) {
                    Some((_, subs)) => subs.push(sub),
                    None => props.push((k, vec![sub])),
                }
            }
            required.extend(
                p.get("required")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            );
            match p.get("additionalProperties") {
                Some(Value::Bool(false)) => closed = true,
                Some(extra) if extra.is_object() => extra_schema = Some(extra),
                _ => {}
            }
            let f = Self::facts(&[*p]);
            if p.get("minProperties").and_then(Value::as_u64).unwrap_or(0) > 0 {
                self.add(path, Some(json!({})), "items", "reject", ctx, &f);
            }
            if let Some(max) = p.get("maxProperties").and_then(Value::as_u64)
                && let Some(first) = v.values().next()
            {
                let mut more = v.clone();
                for i in 0..=max as usize {
                    more.insert(format!("zz{i}"), first.clone());
                }
                self.add(path, Some(Value::Object(more)), "items", "reject", ctx, &f);
            }
        }
        let child = |k: &str| {
            let mut p = path.to_vec();
            p.push(P::K(k.to_string()));
            p
        };
        if closed {
            self.add(
                &child("zz_unknown"),
                Some(json!(1)),
                "extra",
                "reject",
                &[],
                &Map::new(),
            );
        }
        let mut done = BTreeSet::new();
        for k in required {
            if v.contains_key(k) && done.insert(k) {
                let subs: Vec<&Value> = props
                    .iter()
                    .filter(|(n, _)| n.as_str() == k)
                    .flat_map(|(_, s)| s.iter().flat_map(|s| self.s.parts(s)))
                    .collect();
                self.add(&child(k), None, "missing", "reject", &subs, &Map::new());
            }
        }
        for (k, subs) in props {
            let mut sctx = vec![];
            for s in &subs {
                sctx.extend(self.s.parts(s));
            }
            let all = Box::leak(Box::new(
                json!({"allOf": subs.iter().map(|s| (*s).clone()).collect::<Vec<_>>()}),
            ));
            match v.get(k) {
                Some(x) => self.walk(all, x, &child(k), &[]),
                None => self.scalar(all, &child(k), &sctx, false),
            }
        }
        if let Some(extra) = extra_schema {
            // Entries read under the field's own notes (recipe values, take names).
            for (k, x) in v {
                if !props_has(parts, k) {
                    self.walk(extra, x, &child(k), ctx);
                }
            }
            let mut ectx = ctx.to_vec();
            ectx.extend(self.s.parts(extra));
            self.scalar(extra, &child("zz_unknown"), &ectx, false);
        }
    }
}

fn props_has(parts: &[&Value], k: &str) -> bool {
    parts
        .iter()
        .any(|p| p.get("properties").and_then(|ps| ps.get(k)).is_some())
}

fn apply(instance: &Value, path: &[P], value: &Option<Value>) -> Value {
    let Some((last, init)) = path.split_last() else {
        return value.clone().unwrap();
    };
    let mut out = instance.clone();
    let mut node = &mut out;
    for p in init {
        node = match p {
            P::K(k) => &mut node[k.as_str()],
            P::I(i) => &mut node[*i],
        };
    }
    match (last, value) {
        (P::K(k), None) => {
            node.as_object_mut().unwrap().remove(k);
        }
        (P::K(k), Some(v)) => node[k.as_str()] = v.clone(),
        (P::I(i), Some(v)) => node[*i] = v.clone(),
        (P::I(_), None) => unreachable!(),
    }
    out
}

// ---------------------------------------------------------------- the cases

struct Case {
    input: String,
    label: String,
    op: Option<usize>,
    m: Mutation,
    full: Value,
    schema: bool,
}

fn cases(all: &Value) -> Vec<Case> {
    let mut out = vec![];
    for (name, entry) in all["inputs"].as_object().unwrap() {
        let doc = &entry["schema"];
        let s = Schema { doc };
        let examples = doc["examples"].as_array().unwrap();
        let mut push = |label: String, op: Option<usize>, m: Mutation, full: Value| {
            let schema = s.valid(&full, doc);
            out.push(Case {
                input: name.clone(),
                label,
                op,
                m,
                full,
                schema,
            });
        };
        let example = |v: &Value| Mutation {
            path: vec![],
            value: Some(v.clone()),
            kind: "example",
            intent: "accept",
            excused: false,
            facts: Map::new(),
        };
        if name == "edit" {
            let batch = examples[0].as_array().unwrap();
            let op_schema = &doc["$defs"]["edit_op"];
            for (k, op) in batch.iter().enumerate() {
                let mut g = Generator {
                    s: &s,
                    out: vec![],
                    seen: BTreeSet::new(),
                };
                g.walk(op_schema, op, &[], &[]);
                for m in g.out {
                    let mut full = batch[..k].to_vec();
                    full.push(apply(op, &m.path, &m.value));
                    push(format!("op {k}"), Some(k), m, Value::Array(full));
                }
            }
            let reject = |v: Value, kind| Mutation {
                path: vec![],
                value: Some(v),
                kind,
                intent: "reject",
                excused: false,
                facts: Map::new(),
            };
            for (v, kind) in [
                (json!("x"), "type"),
                (json!([]), "items"),
                (json!(vec![batch[0].clone(); 257]), "items"),
                (Value::Null, "null"),
            ] {
                push("root".into(), None, reject(v.clone(), kind), v);
            }
            push(
                "example 0".into(),
                None,
                example(&examples[0]),
                examples[0].clone(),
            );
            continue;
        }
        for (i, ex) in examples.iter().enumerate() {
            push(format!("example {i}"), None, example(ex), ex.clone());
            let mut g = Generator {
                s: &s,
                out: vec![],
                seen: BTreeSet::new(),
            };
            g.walk(doc, ex, &[], &[]);
            for m in g.out {
                let full = apply(ex, &m.path, &m.value);
                push(format!("example {i}"), None, m, full);
            }
        }
    }
    out
}

/// The story the examples tell: `new`, the edit batch, take `a`.
struct Fixture {
    root: PathBuf,
    base: Vec<u8>,
    score: PathBuf,
}

/// Mono PCM16 silence at 8 kHz.
fn silent_wav(seconds: u32) -> Vec<u8> {
    let size = 16_000 * seconds;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes()); // PCM
    wav.extend(1_u16.to_le_bytes()); // mono
    wav.extend(8_000_u32.to_le_bytes());
    wav.extend(16_000_u32.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.resize(44 + size as usize, 0);
    wav
}

fn write_silence(dir: &Path, seconds: u32) {
    fs::write(dir.join("silence.wav"), silent_wav(seconds)).unwrap();
}

fn import_silence(b: &Bin, dir: &Path) -> Value {
    write_silence(dir, 2);
    let imported = b.ok(dir, &["audio", "import", "base.json", "silence.wav"]);
    assert_eq!(imported["frames"], 96_000);
    imported
}

fn fixture(b: &Bin, all: &mut Value, root: &Path) -> Fixture {
    let ex = |n: &str| all["inputs"][n]["schema"]["examples"].clone();
    let dir = root.join("fixture");
    fs::create_dir_all(&dir).unwrap();
    let new = ex("new")[0].to_string();
    b.ok(&dir, &["new", "base.json", &new]);
    b.ok(&dir, &["new", "score.json", &new]);
    b.ok(&dir, &["edit", "score.json", &ex("edit")[0].to_string()]);
    b.ok(&dir, &["take", "score.json", "save", "a"]);
    // Keep the original example check above. Bind its placeholders before
    // generating mutations so even invalid hash mutations reach the CLI intact.
    let imported = import_silence(b, &dir);
    let batch = all["inputs"]["edit"]["schema"]["examples"][0]
        .as_array_mut()
        .unwrap();
    let add = batch
        .iter_mut()
        .find(|op| op["op"] == "clip" && op["change"]["action"] == "add")
        .unwrap();
    let clip = &mut add["change"]["clip"];
    for (field, placeholder) in [("source", "a"), ("converted", "b")] {
        assert_eq!(clip[field], placeholder.repeat(64));
        clip[field] = imported[field].clone();
    }
    Fixture {
        root: root.to_path_buf(),
        base: fs::read(dir.join("base.json")).unwrap(),
        score: dir.join("score.json"),
    }
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
}

/// (accepted, error, wrote nothing); `None` when the request cannot be one
/// argument (Linux allows 128 KiB, the edit limit).
fn run_case(b: &Bin, fx: &Fixture, n: usize, case: &Case) -> Option<(bool, String, bool)> {
    let text = case.full.to_string();
    if case.input != "project" && text.len() > 120_000 {
        return None;
    }
    let dir = fx.root.join(format!("case-{n}"));
    fs::create_dir_all(&dir).unwrap();
    let score = fx.score.to_str().unwrap();
    let got = match case.input.as_str() {
        "project" => {
            fs::write(dir.join("p.json"), &text).unwrap();
            let (ok, e) = b.run(&dir, &["inspect", "p.json"]);
            (ok, e, true)
        }
        "new" => {
            let (ok, e) = b.run(&dir, &["new", "n.json", &text]);
            (ok, e, ok || !dir.join("n.json").exists())
        }
        "edit" => {
            fs::write(dir.join("e.json"), &fx.base).unwrap();
            // Prefix cases can leave the example's audio layer in the score.
            if let Some(batch) = case.full.as_array()
                && batch.iter().any(|op| op["op"] == "clip")
                && !batch
                    .iter()
                    .any(|op| op["op"] == "remove_layer" && op["layer"] == "audio_demo")
            {
                copy_dir(&fx.score.with_file_name("base.audio"), &dir.join("e.audio"));
            }
            let (ok, e) = b.run(&dir, &["edit", "e.json", &text]);
            let same = fs::read(dir.join("e.json")).unwrap() == fx.base
                && !dir.join(".e.json.phyzome-undo").exists();
            (ok, e, ok || same)
        }
        "snap" => {
            let wav = fx.score.with_file_name("silence.wav");
            let (ok, e) = b.run(&dir, &["audio", "snap", wav.to_str().unwrap(), &text]);
            (ok, e, true)
        }
        "recipes" | "fit" => {
            let (ok, e) = b.run(&dir, &[&case.input, &text]);
            (ok, e, true)
        }
        "suggest" | "cues" => {
            let (ok, e) = b.run(&dir, &[&case.input, score, &text]);
            (ok, e, true)
        }
        "fit_file" => {
            let (ok, e) = b.run(&dir, &["fit", score, &text]);
            (ok, e, true)
        }
        "preview" | "audition" | "deliver" => {
            let (ok, e) = b.run(&dir, &[&case.input, score, "out.wav", &text]);
            (ok, e, true)
        }
        "take_mix" => {
            let fixture = fx.score.parent().unwrap();
            fs::copy(&fx.score, dir.join("score.json")).unwrap();
            copy_dir(
                &fixture.join(".score.json.phyzome-takes"),
                &dir.join(".score.json.phyzome-takes"),
            );
            let (ok, e) = b.run(&dir, &["take", "score.json", "mix", &text]);
            (ok, e, true)
        }
        other => panic!("no runner for {other}"),
    };
    let _ = fs::remove_dir_all(&dir);
    Some(got)
}

fn fmt(v: &Value) -> String {
    match v.as_f64() {
        _ if is_int(v) => v.to_string(),
        Some(x) => format!("{x}"),
        None => v.as_str().map_or(v.to_string(), String::from),
    }
}

/// accepted, the error text, and whether a refusal wrote nothing.
type Outcome = (bool, String, bool);

/// The words a refusal must contain: the field, where it is, what is allowed.
fn wanted(case: &Case) -> Vec<Vec<String>> {
    let m = &case.m;
    let mut tokens: Vec<Vec<String>> = vec![];
    let mut field = m
        .path
        .iter()
        .rev()
        .find_map(|p| {
            if let P::K(k) = p {
                Some(k.clone())
            } else {
                None
            }
        })
        .unwrap_or_default();
    if case.input == "edit" && field == "value" && m.kind != "missing" {
        // set names its value by its param.
        if let Some(param) = case
            .full
            .as_array()
            .and_then(|b| b.last())
            .and_then(|op| op.get("param"))
            .and_then(Value::as_str)
        {
            field = param.to_string();
        }
    }
    if !field.is_empty() {
        tokens.push(vec![field]);
    }
    match case.op {
        Some(k) => tokens.push(vec![format!("op {k}")]),
        None => {
            let mut prev = String::new();
            for p in &m.path {
                match p {
                    P::I(i) => tokens.push(vec![format!("{prev}[{i}]")]),
                    P::K(k) => prev = k.clone(),
                }
            }
        }
    }
    if m.excused {
        return tokens;
    }
    let f = &m.facts;
    let bound = |k: &str| f.get(k).map(fmt);
    match m.kind {
        "type" | "null" if f.contains_key("const") => tokens.push(vec![fmt(&f["const"])]),
        "type" | "null" => {
            let types: Vec<String> = f
                .get("types")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str().map(String::from))
                .collect();
            let skip_number = types.iter().any(|t| t == "integer");
            let types: Vec<String> = types
                .into_iter()
                .filter(|t| !(skip_number && t == "number"))
                .collect();
            if !types.is_empty() {
                tokens.push(types);
            }
        }
        "range" => match (bound("minimum"), bound("maximum")) {
            (Some(a), Some(b)) => tokens.push(vec![format!("{a}..={b}")]),
            _ => tokens.push(
                ["minimum", "maximum", "exclusiveMinimum"]
                    .iter()
                    .filter_map(|k| bound(k))
                    .collect(),
            ),
        },
        "enum" => tokens.extend(f["enum"].as_array().unwrap().iter().map(|e| vec![fmt(e)])),
        "const" => tokens.push(vec![fmt(&f["const"])]),
        "pattern" => tokens.push(vec![fmt(&f["pattern"]), " are ".into()]),
        "length" => tokens.push(
            ["minLength", "maxLength"]
                .iter()
                .filter_map(|k| bound(k))
                .collect(),
        ),
        "items" => tokens.push(
            ["minItems", "maxItems"]
                .iter()
                .filter_map(|k| bound(k))
                .collect(),
        ),
        // Most closed objects are a fixed set of struct fields, so serde's
        // own "unknown field" wording names the mistake; inside `set`'s
        // `values` object the keys are param names read at runtime, so its
        // own refusal (reusing the single-param form's "unknown parameter")
        // says it instead. Scoped to `values` itself: everywhere else the
        // single "unknown field" phrase stays required.
        "extra" if m.path.iter().any(|p| matches!(p, P::K(k) if k == "values")) => {
            tokens.push(vec!["unknown field".into(), "unknown parameter".into()]);
        }
        "extra" => tokens.push(vec!["unknown field".into()]),
        _ => {}
    }
    tokens.retain(|any| !any.is_empty());
    tokens
}

#[test]
fn standalone_harmony_example_matches_the_edit_schema() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let b = Bin {
        cache: dir.join("cache"),
    };
    fs::create_dir(&b.cache).unwrap();
    let edit = b.ok(dir, &["schema", "edit", "full"]);
    let doc = &edit["schema"];
    let schema = Schema { doc };
    // A real media binding cannot appear in the generic edit batch.
    let line = include_str!("../docs/harmony.md")
        .lines()
        .find_map(|line| line.strip_prefix("phyzome diff song.json '"))
        .unwrap();
    let example: Value = serde_json::from_str(line.strip_suffix('\'').unwrap()).unwrap();
    assert!(schema.valid(&example, doc));
    for (field, value) in [
        ("scale", json!("chromatic")),
        ("interval", json!(0)),
        ("interval", json!(-16)),
        ("root", json!(12)),
        ("min_midi", json!(-1)),
        ("max_midi", json!(128)),
        ("gain", json!(2.01)),
        ("pan", json!(-1.01)),
        ("index", json!(256)),
        ("extra", json!(1)),
    ] {
        let mut invalid = example.clone();
        invalid[field] = value;
        assert!(!schema.valid(&invalid, doc), "{invalid}");
    }
}

#[test]
fn set_schema_accepts_exactly_one_amount() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let b = Bin {
        cache: dir.join("cache"),
    };
    fs::create_dir(&b.cache).unwrap();
    let edit = b.ok(dir, &["schema", "edit", "full"]);
    let doc = &edit["schema"];
    let s = Schema { doc };
    for param in ["gain_db", "tone", "gain"] {
        let mut op = json!({"op":"set","param":param,"layer":"pad"});
        assert!(!s.valid(&op, doc));
        op["by"] = json!(-0.1);
        assert_eq!(s.valid(&op, doc), param != "gain");
        op["value"] = json!(0.5);
        assert!(!s.valid(&op, doc));
        op.as_object_mut().unwrap().remove("by");
        assert!(s.valid(&op, doc));
    }
}

#[test]
fn set_values_schema_covers_every_eligible_param_and_excludes_voice() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let b = Bin {
        cache: dir.join("cache"),
    };
    fs::create_dir(&b.cache).unwrap();
    let params = b.ok(dir, &["params"]);
    let names: Vec<String> = ["layer", "synth", "drum"]
        .iter()
        .flat_map(|g| {
            params["set"][g]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
        })
        .filter(|n| n != "voice")
        .collect();
    assert_eq!(names.len(), 35, "{names:?}");

    let edit = b.ok(dir, &["schema", "edit", "full"]);
    let doc = &edit["schema"];
    let s = Schema { doc };
    let base = json!({"op": "set", "layer": "pad"});

    // `voice` is refused inside `values`, even alone.
    let mut voice = base.clone();
    voice["values"] = json!({"voice": "pad"});
    assert!(!s.valid(&voice, doc), "{voice}");

    // An empty object and a non-object are both refused.
    let mut empty = base.clone();
    empty["values"] = json!({});
    assert!(!s.valid(&empty, doc), "{empty}");
    let mut not_object = base.clone();
    not_object["values"] = json!([1]);
    assert!(!s.valid(&not_object, doc), "{not_object}");

    // `param`, `value` or `by` beside `values` is refused.
    for extra in [
        json!({"param": "tone"}),
        json!({"value": 0.3}),
        json!({"by": 0.1}),
    ] {
        let mut op = base.clone();
        op["values"] = json!({"tone": 0.3});
        for (k, v) in extra.as_object().unwrap() {
            op[k] = v.clone();
        }
        assert!(!s.valid(&op, doc), "{op}");
    }

    let set_branches = doc["$defs"]["edit_op"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| {
            b["oneOf"].as_array().is_some_and(|set| {
                set.iter()
                    .any(|branch| branch["properties"].get("values").is_some())
            })
        })
        .unwrap()["oneOf"]
        .as_array()
        .unwrap()
        .clone();

    for name in &names {
        let mut op = base.clone();
        // Every eligible param accepts the single-param branch's own value
        // as one entry. `gain_db` and `bass_mono_hz` have their own
        // non-plain-range shape (a string alternative, a zero-or-range
        // alternative); every other eligible param is a plain number,
        // boolean or string enum.
        let value = match name.as_str() {
            "gain_db" => json!(1),
            "bass_mono_hz" => json!(0),
            _ => {
                let branch = set_branches
                    .iter()
                    .find(|branch| branch["properties"]["param"]["const"] == *name)
                    .unwrap();
                let mut v = &branch["properties"]["value"];
                // A number or "auto": take the number.
                if let Some(forms) = v.get("oneOf").and_then(Value::as_array) {
                    v = &forms[0];
                }
                if let Some(e) = v.get("enum").and_then(Value::as_array) {
                    e[0].clone()
                } else if v.get("type").and_then(Value::as_str) == Some("boolean") {
                    json!(true)
                } else {
                    let min = v.get("minimum").and_then(Value::as_f64).unwrap();
                    let max = v.get("maximum").and_then(Value::as_f64).unwrap();
                    json!((min + max) / 2.)
                }
            }
        };
        op["values"] = json!({name.as_str(): value});
        assert!(s.valid(&op, doc), "{name}: {op}");
    }

    // `gain` and `gain_db` together is a cross-field rule the binary
    // enforces (tested on the binary in tests/relative_set.rs) and, since
    // `not` is cheap to check here, the schema refuses it too; each alone
    // still validates.
    let mut both = base.clone();
    both["values"] = json!({"gain": 0.5, "gain_db": 1});
    assert!(!s.valid(&both, doc), "{both}");
    let mut gain_only = base.clone();
    gain_only["values"] = json!({"gain": 0.5});
    assert!(s.valid(&gain_only, doc), "{gain_only}");
    let mut gain_db_only = base.clone();
    gain_db_only["values"] = json!({"gain_db": 1});
    assert!(s.valid(&gain_db_only, doc), "{gain_db_only}");

    // `by` works for the two relative params, and is refused for one
    // without a relative form.
    let mut by_tone = base.clone();
    by_tone["values"] = json!({"tone": {"by": 0.1}});
    assert!(s.valid(&by_tone, doc), "{by_tone}");
    let mut by_pan = base.clone();
    by_pan["values"] = json!({"pan": {"by": 0.1}});
    assert!(!s.valid(&by_pan, doc), "{by_pan}");
    let mut by_extra = base.clone();
    by_extra["values"] = json!({"tone": {"by": 0.1, "surprise": 1}});
    assert!(!s.valid(&by_extra, doc), "{by_extra}");
}

#[test]
fn harmony_index_is_described_as_a_clip_index() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let b = Bin {
        cache: dir.join("cache"),
    };
    fs::create_dir(&b.cache).unwrap();
    let edit = b.ok(dir, &["schema", "edit", "full"]);
    let ops = edit["schema"]["$defs"]["edit_op"]["oneOf"]
        .as_array()
        .unwrap();
    let described = |name: &str| {
        let op = ops
            .iter()
            .find(|op| op["properties"]["op"].to_string().contains(name))
            .unwrap();
        op["properties"]["index"]["description"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let harmony = described("\"harmony\"");
    assert!(
        harmony.contains("clip") && !harmony.contains("note"),
        "{harmony}"
    );
    // The note ops keep the note wording.
    assert!(described("\"modify\"").contains("note"));
}

#[test]
fn aligned_output_requires_both_identities() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let b = Bin {
        cache: dir.join("cache"),
    };
    fs::create_dir(&b.cache).unwrap();
    let all = b.ok(dir, &["schema"]);
    let doc = &all["outputs"]["audition_aligned"];
    let schema = Schema { doc };
    b.ok(dir, &["new","p",r#"{"title":"Pair","bpm":120,"beats":3,"seed":9,"layers":[{"id":"lead","voice":"poly"}]}"#]);
    b.ok(dir, &["take", "p", "save", "before"]);
    let mut pair = b.ok(
        dir,
        &[
            "audition",
            "p",
            "pair",
            r#"{"compare":["before","@current"],"aligned":true,"match":false}"#,
        ],
    );
    assert!(schema.valid(&pair, doc), "{pair}");
    pair["versions"][1]
        .as_object_mut()
        .unwrap()
        .remove("revision");
    assert!(!schema.valid(&pair, doc));
}

#[test]
fn transport_output_matches_schema() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bin = Bin {
        cache: dir.join("cache"),
    };
    let all = bin.ok(dir, &["schema"]);
    let doc = &all["outputs"]["transport"];
    let schema = Schema { doc };
    bin.ok(
        dir,
        &[
            "new",
            "p",
            r#"{"title":"Clock","beats":4,"bpm":120,"layers":[{"id":"pad","voice":"pad"}]}"#,
        ],
    );
    let mut p = bin.ok(dir, &["transport", "p", "prepare", "cache.wav"]);
    assert!(schema.valid(&p, doc));
    p["elapsed_frames"] = json!(-1);
    assert!(!schema.valid(&p, doc));
}

#[test]
fn watch_events_match_output_schema() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let b = Bin {
        cache: dir.join("cache"),
    };
    let all = b.ok(dir, &["schema"]);
    let doc = &all["outputs"]["watch"];
    let schema = Schema { doc };
    let ok = |args: &[&str]| b.ok(dir, args);
    fs::write(dir.join("p"), include_bytes!("scores/ensemble.json")).unwrap();
    let first = ok(&["watch", "p"]);
    ok(&["take", "p", "save", "one"]);
    ok(&[
        "edit",
        "p",
        r#"{"op":"set","layer":"pad","param":"gain","value":0.27}"#,
    ]);
    ok(&["take", "p", "save", "two"]);
    ok(&["undo", "p"]);
    ok(&["redo", "p"]);
    ok(&["take", "p", "restore", "one"]);
    ok(&["take", "p", "mix", r#"{"layers":{"pad":"two"}}"#]);
    let mut reply = ok(&["watch", "p", "--since", first["cursor"].as_str().unwrap()]);
    assert_eq!(reply["events"].as_array().unwrap().len(), 5);
    assert!(schema.valid(&reply, doc), "{reply}");
    reply["events"][0]["command"] = json!("invalid");
    assert!(!schema.valid(&reply, doc));
}

#[test]
fn levels_output_matches_its_schema_for_sound_and_silence() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let b = Bin {
        cache: dir.join("cache"),
    };
    fs::create_dir(&b.cache).unwrap();
    let all = b.ok(dir, &["schema"]);
    let doc = &all["outputs"]["levels"];
    let schema = Schema { doc };
    let score = json!({"title":"Levels","bpm":120,"beats":3,"seed":9,
        "layers":[{"id":"lead","voice":"poly","gain":1},{"id":"off","voice":"poly","gain":0}]});
    b.ok(dir, &["new", "p", &score.to_string()]);
    let note = json!({"op":"insert","layer":"lead","note":{"beat":0,"len":1,"key":50,"vel":72}});
    b.ok(dir, &["edit", "p", &note.to_string()]);
    let mut levels = b.ok(dir, &["levels", "p"]);
    assert!(levels["layers"][0]["outline"][0]["peak_dbfs"].is_number());
    assert_eq!(levels["layers"][1]["gain_db"], "silence");
    assert_eq!(levels["layers"][1]["outline"][0]["peak_dbfs"], "silence");
    assert!(schema.valid(&levels, doc), "{levels}");
    // A missing or unconstrained output schema must not pass vacuously.
    levels["layers"][1]["outline"][0]["peak_dbfs"] = json!("invalid");
    assert!(!schema.valid(&levels, doc));

    b.ok(dir, &["render", "p", "out"]);
    let doc = &all["outputs"]["slices"];
    let schema = Schema { doc };
    let slices = b.ok(dir, &["audio", "slices", "out/mix.wav"]);
    assert!(schema.valid(&slices, doc), "{slices}");
    let mut tone = silent_wav(1);
    for (i, sample) in tone[44..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .enumerate()
        .take(7200)
        .skip(800)
    {
        let phase = std::f64::consts::TAU * (i % 40) as f64 / 40.;
        sample.copy_from_slice(&((phase.sin() * 16000.) as i16).to_le_bytes());
    }
    fs::write(dir.join("tone.wav"), tone).unwrap();
    let mut slices = b.ok(dir, &["audio", "slices", "tone.wav"]);
    assert!(!slices["loops"].as_array().unwrap().is_empty());
    assert!(schema.valid(&slices, doc), "{slices}");
    for key in ["regions", "tone", "cuts", "loops"] {
        let row = &slices[key][0];
        for edge in ["start", "end"] {
            let frame = row[format!("{edge}_frame")].as_u64().unwrap();
            assert_eq!(row[format!("{edge}_seconds")], frame as f64 / 48_000.);
        }
        assert!(!row["reason"].as_str().unwrap().is_empty());
        for field in ["reason", "start_seconds", "end_seconds"] {
            let mut invalid = slices.clone();
            invalid[key][0].as_object_mut().unwrap().remove(field);
            assert!(!schema.valid(&invalid, doc));
        }
    }
    for key in ["tone", "cuts"] {
        let row = &slices[key][0];
        assert!((row["hz"].as_f64().unwrap() - 200.).abs() < 1.);
        assert!((row["midi"].as_f64().unwrap() - 55.35).abs() < 0.1);
        assert!((row["cents"].as_f64().unwrap() - 35.).abs() < 10.);
    }
    for field in ["fade_in_frames", "fade_out_frames"] {
        let mut invalid = slices.clone();
        invalid["cuts"][0].as_object_mut().unwrap().remove(field);
        assert!(!schema.valid(&invalid, doc));
        invalid["cuts"][0][field] = json!(97);
        assert!(!schema.valid(&invalid, doc));
    }
    slices["loops"][0]["confidence"] = json!(1.2);
    assert!(!schema.valid(&slices, doc));

    let doc = &all["outputs"]["pitch"];
    assert_eq!(doc["properties"]["observations"]["maxItems"], 60_000);
    assert_eq!(doc["properties"]["notes"]["maxItems"], 12_000);
    let schema = Schema { doc };
    let mut pitch = b.ok(dir, &["audio", "pitch", "out/mix.wav"]);
    assert!(schema.valid(&pitch, doc));
    let snap_doc = &all["outputs"]["snap"];
    let snap_schema = Schema { doc: snap_doc };
    assert!(!snap_schema.valid(&pitch, snap_doc));
    pitch["observations"][0]["key"] = json!(128);
    assert!(!schema.valid(&pitch, doc));

    let mut snap = b.ok(
        dir,
        &[
            "audio",
            "snap",
            "out/mix.wav",
            r#"{"root":2,"scale":"minor"}"#,
        ],
    );
    assert!(snap_schema.valid(&snap, snap_doc));
    snap["correction_cents"][0] = json!(-151);
    assert!(!snap_schema.valid(&snap, snap_doc));

    write_silence(dir, 600);
    let mut silent = b.ok(dir, &["audio", "pitch", "silence.wav"]);
    assert_eq!(silent["frames"], 4_800_000);
    assert_eq!(silent["notes"], json!([]));
    let rows = silent["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 60_000);
    assert_eq!(rows.last().unwrap()["end_frame"], 4_800_000);
    assert!(rows.iter().all(|r| r["confidence"].as_f64() == Some(0.0)));
    assert!(schema.valid(&silent, doc));
    // A null pitch requires exactly zero confidence, not merely low confidence.
    silent["observations"][0]["confidence"] = json!(0.1);
    assert!(!schema.valid(&silent, doc));
}

#[test]
fn the_schema_tells_the_truth() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let b = Bin { cache };
    let mut all = b.ok(temp.path(), &["schema"]);
    // The test scores, written by the binary, are projects the schema accepts.
    for name in ["ensemble", "analog", "motion", "hot", "memory"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/scores/{name}.json"));
        let project: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let doc = &all["inputs"]["project"]["schema"];
        assert!(
            Schema { doc }.valid(&project, doc),
            "tests/scores/{name}.json"
        );
    }
    let fx = fixture(&b, &mut all, temp.path());
    let cases = cases(&all);
    // See the module comment: a debug build skips accepted rendering cases.
    let render =
        !cfg!(debug_assertions) || std::env::var("PHYZOME_SCHEMA_RENDER").is_ok_and(|v| v == "1");
    let rendering = |case: &Case| {
        case.schema
            && matches!(
                case.input.as_str(),
                "preview" | "audition" | "deliver" | "fit_file"
            )
    };
    let not_rendered = if render {
        0
    } else {
        cases.iter().filter(|c| rendering(c)).count()
    };
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Outcome>>> = Mutex::new(vec![None; cases.len()]);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(i) else { break };
                    if !render && rendering(case) {
                        continue;
                    }
                    if let Some((ok, e, nothing)) = run_case(&b, &fx, i, case) {
                        results.lock().unwrap()[i] = Some((ok, e, nothing));
                    }
                }
            });
        }
    });
    let results = results.into_inner().unwrap();
    let mut failures = vec![];
    let (mut agree, mut documented, mut probes_noted, mut named, mut refusals, mut skipped) =
        (0, 0, 0, 0, 0, 0);
    let mut dump = vec![];
    for (case, got) in cases.iter().zip(&results) {
        let Some((binary, error, nothing)) = got else {
            skipped += 1;
            continue;
        };
        let m = &case.m;
        let at = format!(
            "{} {} {:?} {}={}",
            case.input,
            case.label,
            m.path,
            m.kind,
            m.value.as_ref().map_or("deleted".into(), |v| v
                .to_string()
                .chars()
                .take(60)
                .collect::<String>())
        );
        dump.push(json!({"input": case.input, "instance": case.full, "schema": case.schema, "binary": binary}));
        if m.kind == "probe" {
            if !binary && case.schema {
                if m.excused {
                    probes_noted += 1;
                    eprintln!(
                        "probe refused, with a note: {at}: {}",
                        error.chars().take(160).collect::<String>()
                    );
                } else {
                    failures.push(format!("{at}: the binary refuses a value the schema allows, and no note says why: {error}"));
                }
            }
            continue;
        }
        if case.schema == *binary {
            agree += 1;
            if m.intent == "reject" && *binary {
                failures.push(format!("{at}: a wrong value was accepted by both"));
            }
            if m.intent == "accept"
                && !binary
                && !(m.excused && matches!(m.kind, "boundary" | "missing"))
            {
                failures.push(format!("{at}: refused by both: {error}"));
            }
        } else if m.excused && case.schema && !binary && matches!(m.kind, "boundary" | "missing") {
            documented += 1;
        } else {
            failures.push(format!(
                "{at}: schema {} but binary {}: {error}",
                if case.schema { "accepts" } else { "refuses" },
                if *binary { "accepts" } else { "refuses" }
            ));
        }
        // Every refusal of a wrong field names it, where it is and what is allowed.
        if matches!(case.input.as_str(), "project" | "new" | "edit")
            && !binary
            && m.intent == "reject"
        {
            refusals += 1;
            if !nothing {
                failures.push(format!("{at}: a refused input wrote something"));
            }
            let missing: Vec<String> = wanted(case)
                .into_iter()
                .filter(|any| !any.iter().any(|t| error.contains(t.as_str())))
                .map(|any| any.join(" or "))
                .collect();
            if missing.is_empty() {
                named += 1;
            } else {
                failures.push(format!("{at}: the error lacks {missing:?}: {error}"));
            }
        }
    }
    if let Ok(path) = std::env::var("PHYZOME_SCHEMA_DUMP") {
        fs::write(path, serde_json::to_vec(&dump).unwrap()).unwrap();
    }
    eprintln!(
        "{} cases: {agree} agree, {documented} documented cross-field disagreements, {probes_noted} probes refused with a note, {} skipped (argument over 128 KiB), {not_rendered} accepted rendering cases not run (debug build; PHYZOME_SCHEMA_RENDER=1 runs them); {named}/{refusals} refusals named",
        cases.len(),
        skipped - not_rendered
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures
            .iter()
            .take(60)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        cases.len() > 3000 && refusals > 2000,
        "too few cases: {} cases, {refusals} refusals",
        cases.len()
    );
}

#[test]
fn the_pattern_matcher_reads_the_schemas_patterns() {
    for (p, t, ok) in [
        ("^[a-z][a-z0-9_]{0,31}$", "bass_2", true),
        ("^[a-z][a-z0-9_]{0,31}$", "Bass", false),
        ("^[a-z][a-z0-9_]{0,31}$", &"a".repeat(33), false),
        ("^[a-z][a-z0-9_]{0,31}$", &"a".repeat(32), true),
        ("^[a-z][a-z0-9_]{0,31}$", "", false),
        ("^[A-Za-z0-9_.-]{1,64}$", "intro.v2-b", true),
        ("^[A-Za-z0-9_.-]{1,64}$", "a b", false),
        ("^[xX.]{1,128}$", "Xx.x", true),
        ("^[xX.]{1,128}$", "xo", false),
        ("^[xX.]{1,128}$", "", false),
    ] {
        assert_eq!(pattern_ok(p, t), ok, "{p} {t}");
    }
}

// ---------------------------------------------------------------- schema edit OP

/// Every `$ref` target name found anywhere within `v`.
fn ref_targets(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(r)) = m.get("$ref") {
                out.push(r.trim_start_matches("#/$defs/").to_string());
            }
            m.values().for_each(|v| ref_targets(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| ref_targets(v, out)),
        _ => {}
    }
}

/// The `$ref` names reachable from `doc`'s root (everything but `$defs` and
/// `examples`), transitively through `doc["$defs"]`, and any name referenced
/// but missing there.
fn reachable_defs(doc: &Value) -> (BTreeSet<String>, Vec<String>) {
    let mut root = doc.clone();
    let root_obj = root.as_object_mut().unwrap();
    root_obj.remove("$defs");
    root_obj.remove("examples");
    let empty = Map::new();
    let defs = doc["$defs"].as_object().unwrap_or(&empty);
    let mut todo = vec![];
    ref_targets(&root, &mut todo);
    let mut used = BTreeSet::new();
    let mut dangling = vec![];
    while let Some(name) = todo.pop() {
        if !used.insert(name.clone()) {
            continue;
        }
        match defs.get(&name) {
            Some(def) => ref_targets(def, &mut todo),
            None => dangling.push(name),
        }
    }
    (used, dangling)
}

#[test]
fn schema_edit_op_matches_the_full_schema() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let b = Bin { cache };
    let full = b.ok(temp.path(), &["schema", "edit", "full"]);
    let full_doc = &full["schema"];
    let branches = full_doc["$defs"]["edit_op"]["oneOf"].as_array().unwrap();
    let op_names: Vec<&str> = branches
        .iter()
        .map(|br| br["properties"]["op"]["const"].as_str().unwrap())
        .collect();
    let batch = full_doc["examples"][0].as_array().unwrap().clone();
    let required_keys: BTreeSet<String> = [
        "ok", "command", "version", "name", "op", "dialect", "usage", "schema",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    let mut without_examples: Vec<&str> = vec![];
    for &op in &op_names {
        let reply = b.ok(temp.path(), &["schema", "edit", op]);
        assert_eq!(
            reply
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>(),
            required_keys,
            "{op}: keys"
        );
        assert_eq!(reply["ok"], true, "{op}");
        assert_eq!(reply["command"], "schema", "{op}");
        assert_eq!(reply["name"], "edit", "{op}");
        assert_eq!(reply["op"], op, "{op}");
        assert_eq!(reply["dialect"], full_doc["$schema"], "{op}");
        assert_eq!(reply["usage"], full["usage"], "{op}");

        let doc = &reply["schema"];
        assert_eq!(doc["$schema"], full_doc["$schema"], "{op}");
        assert_eq!(doc["title"], full_doc["title"], "{op}");
        assert_eq!(doc["oneOf"], full_doc["oneOf"], "{op}");

        let doc_branches = doc["$defs"]["edit_op"]["oneOf"].as_array().unwrap();
        assert_eq!(doc_branches.len(), 1, "{op}");
        let full_branch = branches
            .iter()
            .find(|br| br["properties"]["op"]["const"] == op)
            .unwrap();
        assert_eq!(&doc_branches[0], full_branch, "{op}");

        let (used, dangling) = reachable_defs(doc);
        assert!(dangling.is_empty(), "{op}: dangling refs {dangling:?}");
        let present: BTreeSet<String> = doc["$defs"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(used, present, "{op}: unreachable or missing definitions");
        for name in &present {
            if name == "edit_op" {
                continue;
            }
            assert_eq!(
                doc["$defs"][name], full_doc["$defs"][name],
                "{op}: {name} changed"
            );
        }

        // Accepts and rejects the same instances as the full document: the
        // op's own occurrences in the worked batch (plus, for `harmony`,
        // which needs a real media binding the generic batch cannot hold,
        // the standalone example `docs/harmony.md` carries), and mutations
        // of them.
        let mut occurrences: Vec<Value> = batch.iter().filter(|o| o["op"] == op).cloned().collect();
        if op == "harmony" {
            let line = include_str!("../docs/harmony.md")
                .lines()
                .find_map(|line| line.strip_prefix("phyzome diff song.json '"))
                .unwrap();
            occurrences.push(serde_json::from_str(line.strip_suffix('\'').unwrap()).unwrap());
        }
        assert!(
            !occurrences.is_empty(),
            "{op}: no example in the edit batch"
        );
        let full_schema = Schema { doc: full_doc };
        let op_schema = Schema { doc };
        for instance in &occurrences {
            assert_eq!(
                full_schema.valid(instance, full_doc),
                op_schema.valid(instance, doc),
                "{op}: {instance}"
            );
            let mut g = Generator {
                s: &full_schema,
                out: vec![],
                seen: BTreeSet::new(),
            };
            g.walk(&full_doc["$defs"]["edit_op"], instance, &[], &[]);
            for m in g.out {
                let mutated = apply(instance, &m.path, &m.value);
                assert_eq!(
                    full_schema.valid(&mutated, full_doc),
                    op_schema.valid(&mutated, doc),
                    "{op} {:?} {} {:?}: schema disagreement",
                    m.path,
                    m.kind,
                    m.value
                );
            }
        }

        // Every kept example is OP alone, accepted by both schemas, and a
        // genuine occurrence in the full schema's own worked batch; track
        // which ops end up with no `examples` key at all.
        match doc.get("examples") {
            Some(examples) => {
                for ex in examples.as_array().unwrap() {
                    assert_eq!(ex["op"], op, "{op}: {ex}");
                    assert!(
                        full_schema.valid(ex, full_doc),
                        "{op}: {ex} invalid against the full schema"
                    );
                    assert!(
                        op_schema.valid(ex, doc),
                        "{op}: {ex} invalid against its own schema"
                    );
                    assert!(
                        batch.contains(ex),
                        "{op}: {ex} is not an occurrence in the full schema's examples"
                    );
                }
            }
            None => without_examples.push(op),
        }
    }

    // `harmony` needs a real media binding (see its standalone example
    // above), which the worked batch cannot hold, so it has no occurrence
    // there and so no `examples` key; every other op does.
    assert_eq!(
        without_examples,
        vec!["harmony"],
        "the ops with no examples key changed"
    );

    let (ok, err) = b.run(temp.path(), &["schema", "edit", "not_an_op"]);
    assert!(!ok, "{err}");
    for &op in &op_names {
        assert!(err.contains(op), "{err}: missing {op}");
    }
}

/// Prints the stdout size of `schema edit OP` for every op and of
/// `schema edit full` (run with `-- --nocapture` to see the table).
#[test]
fn schema_edit_op_shrinks_the_reply() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let b = Bin { cache };
    let (ok, full_text) = b.run(temp.path(), &["schema", "edit", "full"]);
    assert!(ok, "{full_text}");
    let full_len = full_text.len();
    println!("schema edit full: {full_len} bytes");
    let full: Value = serde_json::from_str(&full_text).unwrap();
    let op_names: Vec<String> = full["schema"]["$defs"]["edit_op"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|br| {
            br["properties"]["op"]["const"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    for op in &op_names {
        let (ok, text) = b.run(temp.path(), &["schema", "edit", op]);
        assert!(ok, "{op}: {text}");
        println!("schema edit {op}: {} bytes", text.len());
        assert!(
            text.len() < full_len,
            "schema edit {op}: {} >= {full_len}",
            text.len()
        );
    }
}

/// `notes` rows are kept in the order they were written (`inspect`'s
/// indexes follow that order), not resorted into key order.
#[test]
fn notes_rows_description_says_written_order_not_key_order() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let b = Bin { cache };
    let reply = b.ok(temp.path(), &["schema", "edit", "notes"]);
    let description =
        reply["schema"]["$defs"]["edit_op"]["oneOf"][0]["properties"]["rows"]["description"]
            .as_str()
            .unwrap();
    assert!(
        !description.contains("key order"),
        "still claims key order: {description}"
    );
    assert!(
        description.contains("order written") && description.contains("index"),
        "does not say the kept order and that index follows it: {description}"
    );
}

/// `@PATH` refuses a symbolic link and any file with more than one
/// hard link; that restriction is named in the schema's general notes.
#[test]
fn schema_notes_state_the_at_path_link_restriction() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let b = Bin { cache };
    let reply = b.ok(temp.path(), &["schema"]);
    let notes = reply["notes"].as_array().unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n.as_str().is_some_and(|s| s.contains("symbolic link"))),
        "no schema note mentions the symbolic link restriction: {notes:?}"
    );
}

#[test]
fn schema_edit_prints_a_short_index_of_every_op() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let b = Bin { cache };
    let (ok, text) = b.run(temp.path(), &["schema", "edit"]);
    assert!(ok, "{text}");
    assert!(text.len() <= 6000, "{} bytes", text.len());
    assert_eq!(text.lines().count(), 1);
    let index: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        index.as_object().unwrap().keys().collect::<Vec<_>>(),
        [
            "command", "examples", "more", "name", "ok", "ops", "usage", "version"
        ]
    );
    assert_eq!(index["name"], "edit");

    let full = b.ok(temp.path(), &["schema", "edit", "full"]);
    assert_eq!(index["usage"], full["usage"]);
    let branches = full["schema"]["$defs"]["edit_op"]["oneOf"]
        .as_array()
        .unwrap();
    let ops = index["ops"].as_object().unwrap();
    assert_eq!(ops.len(), branches.len());
    for branch in branches {
        let name = branch["properties"]["op"]["const"].as_str().unwrap();
        assert_ne!(name, "full", "an op would hide `schema edit full`");
        let row = &ops[name];
        assert!(!row["does"].as_str().unwrap().is_empty(), "{name}");
        // `set` is the one op with several forms.
        let forms: Vec<&Value> = match branch["oneOf"].as_array() {
            Some(forms) => forms.iter().collect(),
            None => vec![branch],
        };
        let fields: BTreeSet<&str> = forms
            .iter()
            .flat_map(|f| f["properties"].as_object().unwrap().keys())
            .map(String::as_str)
            .filter(|k| *k != "op")
            .collect();
        let required: BTreeSet<&str> = fields
            .iter()
            .copied()
            .filter(|field| {
                forms
                    .iter()
                    .all(|f| f["required"].as_array().unwrap().contains(&json!(field)))
            })
            .collect();
        let listed = |key: &str| -> BTreeSet<&str> {
            row[key]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect())
                .unwrap_or_default()
        };
        assert_eq!(listed("required"), required, "{name}");
        assert_eq!(
            listed("optional"),
            fields.difference(&required).copied().collect(),
            "{name}"
        );
    }
    assert_eq!(ops["set"]["required"], json!(["layer"]));

    // The examples are taken from the worked batch, and work as one edit.
    let examples = index["examples"].as_array().unwrap();
    assert!((2..=3).contains(&examples.len()), "{examples:?}");
    let batch = full["schema"]["examples"][0].as_array().unwrap();
    for example in examples {
        assert!(batch.contains(example), "{example}");
    }
    assert!(
        examples
            .iter()
            .any(|e| e["op"] == "set" && !e["by"].is_null())
    );
    assert!(examples.iter().any(|e| e["op"] == "notes"));
    let all = b.ok(temp.path(), &["schema"]);
    let new = all["inputs"]["new"]["schema"]["examples"][0].to_string();
    b.ok(temp.path(), &["new", "song.json", &new]);
    b.ok(
        temp.path(),
        &["edit", "song.json", &index["examples"].to_string()],
    );

    let more = index["more"].as_str().unwrap();
    assert!(more.contains("schema edit OP") && more.contains("schema edit full"));
}

#[test]
fn schema_edit_full_is_the_document_bare_schema_holds() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let b = Bin { cache };
    let full = b.ok(temp.path(), &["schema", "edit", "full"]);
    let all = b.ok(temp.path(), &["schema"]);
    assert_eq!(full["schema"], all["inputs"]["edit"]["schema"]);
    assert_eq!(full["usage"], all["inputs"]["edit"]["usage"]);
    assert_eq!(full["notes"], all["notes"]);
    assert_eq!(full["keywords"], all["keywords"]);
}
