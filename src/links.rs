//! Suggestions: "after WHEN, suggest THEN", with template variables and a count.
//!
//!     mkdir {dir}                                ->  cd {dir}
//!     git clone https://{host}/{user}/{repo}.git ->  cd {repo}
//!     git add ...                                ->  git commit -m "{message}"
//!
//!     {name}      one argument, or part of one (v{major}.{minor})
//!     {name...}   one or more arguments
//!     ...         anything or nothing, not captured (its own word, WHEN only)
//!     {message}   in THEN: a commit message made from the names of the staged files
//!     {ai: ...}   in THEN: a commit message the AI writes, and how. Gone while the AI is off
//!     {{x}}       a literal {x}
//!
//! Existing manual weights remain readable. Newly taught suggestions start with a small
//! prior, and a preferred suggestion takes precedence while its context matches.
use crate::shellparse::{self as sp, Tok};
use crate::store::is_sensitive;
use crate::util;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// An initial prior. As real observations accumulate they outweigh this.
pub const DEFAULT_COUNT: i64 = 4;
pub const MOST: i64 = 1000;
pub const ANY: &str = "...";

/// Something a person asked for that can't be done. The text says why.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem(pub String);
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<&str> for Problem {
    fn from(s: &str) -> Self {
        Problem(s.into())
    }
}
impl From<String> for Problem {
    fn from(s: String) -> Self {
        Problem(s)
    }
}

/// Pinning a built-in or learned rule must be reversible without teaching it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Origin {
    #[default]
    Legacy,
    Taught,
    Pin,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Link {
    pub preferred: bool,
    pub origin: Origin,
    pub id: i64,
    pub when: String,
    pub then: String,
    pub count: i64,
    pub ts: f64, // when it was set
}

impl Link {
    pub fn json(&self) -> Value {
        let mut row = json!({"id": self.id, "when": self.when, "then": self.then, "count": self.count, "ts": self.ts});
        if self.preferred { row["preferred"] = json!(true); }
        if self.origin == Origin::Pin { row["pin_only"] = json!(true); }
        if self.origin == Origin::Taught { row["taught"] = json!(true); }
        row
    }

    pub fn from_row(r: &Value) -> Result<Self, Problem> {
        let (when, then, count) = validate(&r["when"], &r["then"], &count_of(r))?;
        let preferred = r["preferred"] == true;
        let origin = if preferred && r["pin_only"] == true { Origin::Pin }
            else if r["taught"] == true { Origin::Taught } else { Origin::Legacy };
        Ok(Self { when, then, count, preferred, origin, ..Self::default() })
    }
}

// ----------------------------------------------------------------- templates
/// A `{name}`, `{name...}` or `{{literal}}` inside a template.
pub struct Var<'a> {
    pub start: usize,
    pub end: usize,
    pub name: &'a str,
    pub many: bool,
    pub literal: bool, // name is then the text between {{ and }}
    pub ai: bool,      // and here what to write
}

pub fn vars(s: &str) -> Vec<Var<'_>> {
    fn one(s: &str, i: usize) -> Option<Var<'_>> {
        if let Some(rest) = s[i..].strip_prefix("{{") {
            if let Some(n) = rest.find("}}").filter(|&n| !rest[..n].contains('\n')) {
                return Some(Var { start: i, end: i + n + 4, name: &rest[..n], many: false, literal: true, ai: false });
            }
        }
        let rest = &s[i + 1..];
        let n = rest.find('}').filter(|_| !s[..i].ends_with('$'))?;
        if let Some(what) = rest[..n].strip_prefix("ai:").map(str::trim).filter(|w| !w.is_empty()) {
            return Some(Var { start: i, end: i + n + 2, name: what, many: false, literal: false, ai: true });
        }
        let (name, many) = rest[..n].strip_suffix(ANY).map_or((&rest[..n], false), |x| (x, true));
        let ok = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        ok.then_some(Var { start: i, end: i + n + 2, name, many, literal: false, ai: false })
    }
    let (mut out, mut i) = (Vec::new(), 0);
    while let Some(k) = s[i..].find('{') {
        match one(s, i + k) {
            Some(v) => {
                i = v.end;
                out.push(v);
            }
            None => i += k + 1,
        }
    }
    out
}

pub fn variables(tmpl: &str) -> Vec<&str> {
    vars(tmpl).into_iter().filter(|v| !v.literal && !v.ai).map(|v| v.name).collect()
}

/// The variable that is all of `s`, if there is one.
fn whole(s: &str) -> Option<(&str, bool)> {
    vars(s).into_iter().find(|v| !v.literal && !v.ai && v.start == 0 && v.end == s.len()).map(|v| (v.name, v.many))
}

/// Who writes the message in a suggestion.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Writer<'a> {
    Files, // it's made from their names
    Ai(&'a str), // told this
}

pub fn writer(then: &str) -> Option<Writer<'_>> {
    vars(then).iter().find_map(|v| match v.name {
        _ if v.literal => None,
        what if v.ai => Some(Writer::Ai(what)),
        "message" => Some(Writer::Files),
        _ => None,
    })
}

pub fn by_ai(then: &str) -> bool {
    matches!(writer(then), Some(Writer::Ai(_)))
}

// ------------------------------------------------------------------ matching
/// Each variable's value, and its raw text ("" if it's only part of a word).
pub type Env = HashMap<String, (String, String)>;

/// Match one word against a template word like `{user}/{repo}.git`.
fn match_word(tmpl: &str, word: &str) -> Option<Vec<(String, String)>> {
    enum Piece<'a> {
        Text(String),
        Var(&'a str),
    }
    let (mut pieces, mut last) = (Vec::new(), 0);
    for v in vars(tmpl) {
        pieces.push(Piece::Text(tmpl[last..v.start].to_owned()));
        pieces.push(if v.literal { Piece::Text(format!("{{{}}}", v.name)) } else { Piece::Var(v.name) });
        last = v.end;
    }
    pieces.push(Piece::Text(tmpl[last..].to_owned()));
    fn walk(p: &[Piece], s: &str, got: &mut Vec<(String, String)>) -> bool {
        match p.first() {
            None => s.is_empty(),
            Some(Piece::Text(t)) => s.strip_prefix(t.as_str()).is_some_and(|rest| walk(&p[1..], rest, got)),
            Some(Piece::Var(name)) => {
                if let Some(v) = got.iter().find(|g| g.0 == *name).map(|g| g.1.clone()) {
                    return s.strip_prefix(v.as_str()).is_some_and(|rest| walk(&p[1..], rest, got));
                }
                for (i, c) in s.char_indices() {
                    if c == '/' {
                        return false;
                    }
                    let end = i + c.len_utf8();
                    got.push((name.to_string(), s[..end].to_owned()));
                    if walk(&p[1..], &s[end..], got) {
                        return true;
                    }
                    got.pop();
                }
                false
            }
        }
    }
    // A single stem before a file extension may include directories.
    // In multi-part patterns like {owner}/{repo}, keep the boundaries.
    if let [Piece::Text(start), Piece::Var(name), Piece::Text(end)] = pieces.as_slice() {
        if start.is_empty() && end.starts_with('.') && !end.contains('/') {
            let stem = word.strip_suffix(end)?;
            if stem.is_empty() || stem.starts_with('-') || stem.ends_with('/') { return None; }
            return Some(vec![(name.to_string(), stem.to_owned())]);
        }
    }
    let mut got = Vec::new();
    walk(&pieces, word, &mut got).then_some(got)
}

fn match_tokens(pat: &[Tok], toks: &[&Tok], cmd: &str, env: &Env) -> Option<Env> {
    let Some(p) = pat.first() else { return toks.is_empty().then(|| env.clone()) };
    if p.value == ANY && p.quote.is_none() {
        return (0..=toks.len()).find_map(|k| match_tokens(&pat[1..], &toks[k..], cmd, env));
    }
    if let Some((name, many)) = whole(&p.value) {
        let most = if many { toks.len() } else { toks.len().min(1) };
        for k in 1..=most {
            let part = &toks[..k];
            if part[k - 1].op || (!many && part[0].value.starts_with('-')) {
                return None;
            }
            let value = part.iter().map(|t| t.value.as_str()).collect::<Vec<_>>().join(" ");
            if env.get(name).is_some_and(|e| e.0 != value) {
                continue;
            }
            let mut env = env.clone();
            env.insert(name.to_owned(), (value, cmd[part[0].start..part[k - 1].end].to_owned()));
            if let Some(found) = match_tokens(&pat[1..], &toks[k..], cmd, &env) {
                return Some(found);
            }
        }
        return None;
    }
    let t = toks.first().filter(|t| t.op == p.op)?;
    if !p.value.contains('{') {
        return if p.value == t.value { match_tokens(&pat[1..], &toks[1..], cmd, env) } else { None };
    }
    let mut env = env.clone();
    for (name, value) in match_word(&p.value, &t.value)? {
        if env.get(&name).is_some_and(|e| e.0 != value) {
            return None;
        }
        env.insert(name, (value, String::new()));
    }
    match_tokens(&pat[1..], &toks[1..], cmd, &env)
}

/// Bind WHEN's variables against a command, or None if it doesn't match.
pub fn matches(when: &str, cmd: &str, strict: bool) -> Option<Env> {
    let (pat, toks) = (sp::lex(when), sp::lex(cmd));
    if pat.is_empty() || toks.is_empty() {
        return None;
    }
    let all: Vec<&Tok> = toks.iter().collect();
    match_tokens(&pat, &all, cmd, &Env::new()).or_else(|| {
        // `mkdir {a}` should also match `mkdir -p x`: ignore flags that WHEN doesn't mention
        let slim: Vec<&Tok> =
            toks.iter().filter(|t| t.op || !t.value.starts_with('-') || pat.iter().any(|p| p.value == t.value)).collect();
        if strict || slim.len() == all.len() { None } else { match_tokens(&pat, &slim, cmd, &Env::new()) }
    })
}

/// Put the values in, each quoted for the place it lands in.
pub fn fill(then: &str, env: &Env, msg: &mut dyn FnMut() -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let (mut last, mut quote) = (0, None::<char>);
    for v in vars(then) {
        let text = &then[last..v.start];
        let mut it = text.chars();
        while let Some(c) = it.next() {
            if c == '\\' && quote != Some('\'') {
                it.next();
            } else if (c == '"' || c == '\'') && quote.map_or(true, |q| q == c) {
                quote = if quote.is_some() { None } else { Some(c) };
            }
        }
        out.push_str(text);
        last = v.end;
        if v.literal {
            out.push_str(&format!("{{{}}}", v.name));
            continue;
        }
        let (value, raw) = match env.get(v.name) {
            _ if v.ai => (msg()?, String::new()),
            Some(e) => e.clone(),
            None if v.name == "message" => (msg()?, String::new()),
            None => return None,
        };
        if value.is_empty() {
            return None;
        }
        out.push_str(&match quote {
            Some('"') => sp::escape_dq(&value),
            Some(_) => value.replace('\'', "'\\''"),
            None if raw.is_empty() => util::quote(&value),
            None => raw,
        });
    }
    out.push_str(&then[last..]);
    Some(out)
}

pub fn suggest(when: &str, then: &str, prev: &str, msg: &mut dyn FnMut() -> Option<String>) -> Option<String> {
    fill(then, &matches(when, prev, false)?, msg)
}

// ---------------------------------------------------------- checking, storing
pub fn validate(when: &Value, then: &Value, count: &Value) -> Result<(String, String, i64), Problem> {
    let text = |v: &Value| v.as_str().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).ok_or(Problem::from("Both commands are needed."));
    let (when, then) = (text(when)?, text(then)?);
    if when.contains('\n') || then.contains('\n') || util::len(&when).max(util::len(&then)) > 400 {
        return Err("Each command must be a single line under 400 characters.".into());
    }
    if is_sensitive(&when) || is_sensitive(&then) {
        return Err("That looks like it contains a password or token, so it wasn't saved.".into());
    }
    let count = count.as_f64().filter(|n| (1.0..=MOST as f64).contains(n)).ok_or(Problem(format!("The count must be a number from 1 to {MOST}.")))?;
    let first = sp::lex(&when);
    if first.first().map_or(true, |t| t.value == ANY || whole(&t.value).is_some()) {
        return Err("The first command must start with a program name, like mkdir.".into());
    }
    if let Some(v) = vars(&when).iter().find(|v| v.many && !first.iter().any(|t| t.value == when[v.start..v.end])) {
        return Err(format!("{} must be a separate word.", &when[v.start..v.end]).into());
    }
    if vars(&when).iter().any(|v| v.ai) {
        return Err("{ai: ...} only works in the second command.".into());
    }
    let written: Vec<_> = vars(&then).into_iter().filter(|v| v.ai || (!v.literal && v.name == "message")).collect();
    if written.len() > 1 {
        return Err("Only one part of the message can be written for you.".into());
    }
    let message = sp::message_tokens(&then).into_iter().next().filter(|t| sp::head(&then) == "git commit" && then[t.start..].starts_with('"'));
    if written.iter().any(|v| v.ai && !message.as_ref().is_some_and(|t| t.start < v.start && v.end < t.end)) {
        return Err("The AI only writes commit messages, so {ai: ...} goes in:  git commit -m \"...\"".into());
    }
    let known = variables(&when);
    if let Some(v) = variables(&then).iter().find(|v| !known.contains(v) && **v != "message") {
        return Err(format!("{{{v}}} is used in the second command but not in the first.").into());
    }
    if sp::lex(&then).iter().any(|t| t.value == ANY) {
        return Err("... only works in the first command. Name it, like {files...}, to reuse it.".into());
    }
    Ok((when, then, count.round_ties_even() as i64))
}

fn removal(when: &str, then: &str) -> Result<(String, String), Problem> {
    let (when, checked, _) = validate(&json!(when), &json!(if then.trim().is_empty() { "ls" } else { then }), &json!(1))?;
    Ok((when, if then.trim().is_empty() { String::new() } else { checked }))
}

/// How many uses a saved one is worth. Up to 0.2 they had a score in percent, and 0 was "never",
/// which is the same as removed now.
pub fn count_of(row: &Value) -> Value {
    let new = row.get("count").or(row.get("score"));
    new.cloned().unwrap_or(json!(DEFAULT_COUNT))
}

/// Someone's own suggestions. The file is read again when it changes on disk.
#[derive(Default)]
pub struct Links {
    path: PathBuf,
    pub items: Vec<Link>,
    /// Learned or built-in ones that someone removed. Without a `then` it's all of them.
    pub removed: Vec<Link>,
    pub error: Option<String>,
    sig: Option<(i64, i64, u64, u64)>,
}

impl Links {
    pub fn open(path: &Path) -> Links {
        let mut l = Links { path: path.into(), items: vec![], removed: vec![], error: None, sig: None };
        l.refresh();
        l
    }

    fn stat(&self) -> Option<(i64, i64, u64, u64)> {
        self.path.metadata().ok().map(|m| (m.mtime(), m.mtime_nsec(), m.size(), m.ino()))
    }

    /// True if there was something new.
    pub fn refresh(&mut self) -> bool {
        let sig = self.stat();
        if sig == self.sig {
            return false;
        }
        self.sig = sig;
        if sig.is_none() {
            (self.items, self.removed, self.error) = (vec![], vec![], None);
            return true;
        }
        match self.read() {
            Ok((items, removed)) => (self.items, self.removed, self.error) = (items, removed, None),
            // keep the last good set
            Err(e) => self.error = Some(format!("{}: {e}", self.path.file_name().unwrap_or_default().to_string_lossy())),
        }
        true
    }

    fn read(&self) -> Result<(Vec<Link>, Vec<Link>), String> {
        let raw = std::fs::read(&self.path).map_err(|e| e.to_string())?;
        let rows: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        let saved = self.sig.map_or(0.0, |s| s.0 as f64); // for those written by hand
        let (mut items, mut removed) = (Vec::new(), Vec::new());
        for (n, r) in rows.as_array().ok_or("it should be a list of suggestions")?.iter().enumerate() {
            if r["removed"] == true || count_of(r) == 0 {
                // "Never" was about the whole commit, so that people's own message came first. It does now.
                if r["removed"] != true && writer(r["then"].as_str().unwrap_or("")).is_some() {
                    continue;
                }
                let (when, then) = removal(r["when"].as_str().unwrap_or(""), r["then"].as_str().unwrap_or("")).map_err(|e| e.0)?;
                removed.push(Link { id: 0, when, then, count: 0, ts: r["ts"].as_f64().unwrap_or(saved), ..Link::default() });
                continue;
            }
            let mut item = Link::from_row(r).map_err(|e| e.0)?;
            item.id = r["id"].as_i64().unwrap_or(n as i64 + 1);
            item.ts = r["ts"].as_f64().unwrap_or(saved);
            items.push(item);
        }
        if items.iter().map(|x| x.id).collect::<HashSet<_>>().len() != items.len() {
            for (n, x) in items.iter_mut().enumerate() {
                x.id = n as i64 + 1;
            }
        }
        Ok((items, removed))
    }

    fn save(&mut self) -> Result<(), Problem> {
        let gone = |x: &Link| json!({"when": x.when, "then": x.then, "removed": true, "ts": x.ts});
        let rows: Vec<_> = self.items.iter().map(Link::json).chain(self.removed.iter().map(gone)).collect();
        util::replace_file(&self.path, &(serde_json::to_string_pretty(&rows).unwrap() + "\n"), 0o600)
            .map_err(|e| Problem(format!("Couldn't save {}: {e}", self.path.display())))?;
        self.sig = self.stat();
        Ok(())
    }

    fn writable(&mut self) -> Result<(), Problem> {
        self.refresh();
        match &self.error {
            Some(e) => Err(format!("Fix the file first, so nothing in it is lost. {e}").into()),
            None => Ok(()),
        }
    }

    pub fn index(&self, id: i64) -> Result<usize, Problem> {
        self.items.iter().position(|x| x.id == id).ok_or_else(|| format!("There is no suggestion {id}.").into())
    }

    fn put_row(&mut self, mut row: Link, id: Option<i64>) -> Result<Link, Problem> {
        let same = self.items.iter().find(|x| x.when == row.when && x.then == row.then).map(|x| x.id);
        if let Some(id) = id {
            self.index(id)?;
            if same.is_some_and(|s| s != id) {
                return Err("You already have that suggestion.".into());
            }
        }
        row.id = id.or(same).unwrap_or_else(|| self.items.iter().map(|x| x.id).max().unwrap_or(0) + 1);
        row.ts = util::now();
        self.removed.retain(|x| x.when != row.when || x.then != row.then);
        self.items.retain(|x| x.id != row.id);
        if row.preferred {
            self.clear_preference(&row.when);
        }
        self.items.push(row.clone());
        Ok(row)
    }

    #[cfg(test)]
    pub fn put(&mut self, when: &Value, then: &Value, count: &Value, id: Option<i64>) -> Result<Link, Problem> {
        self.writable()?;
        let (when, then, count) = validate(when, then, count)?;
        let x = self.put_row(Link { when, then, count, ..Link::default() }, id)?;
        self.save()?;
        Ok(x)
    }

    pub fn teach(&mut self, when: &str, then: &str, id: Option<i64>) -> Result<Link, Problem> {
        self.writable()?;
        let (when, then, count) = validate(&json!(when), &json!(then), &json!(DEFAULT_COUNT))?;
        let preferred = self.items.iter().any(|x| x.preferred && id.map_or(x.when == when && x.then == then, |id| x.id == id));
        let x = self.put_row(Link { when, then, count, preferred, origin: Origin::Taught, ..Link::default() }, id)?;
        self.save()?;
        Ok(x)
    }

    fn clear_preference(&mut self, when: &str) {
        self.items.retain_mut(|x| {
            if x.when != when { return true; }
            x.preferred = false;
            x.origin != Origin::Pin
        });
    }

    pub fn prefer(&mut self, when: &str, then: Option<&str>) -> Result<(), Problem> {
        self.writable()?;
        if let Some(then) = then {
            let (when, then, count) = validate(&json!(when), &json!(then), &json!(1))?;
            let mut row = self.items.iter().find(|x| x.when == when && x.then == then).cloned()
                .unwrap_or(Link { when, then, count, origin: Origin::Pin, ..Link::default() });
            row.preferred = true;
            self.put_row(row, None)?;
        } else {
            self.clear_preference(when.trim());
        }
        self.save()
    }

    pub fn merge(&mut self, rows: &[Link]) -> Result<(), Problem> {
        self.writable()?;
        for row in rows {
            self.put_row(row.clone(), None)?;
        }
        self.save()
    }

    /// Remove THEN after WHEN, whoever it came from, or everything after WHEN if THEN is empty.
    /// Built-in and learned ones are worked out again each time, so it's noted that they're gone.
    pub fn remove(&mut self, when: &str, then: &str) -> Result<(), Problem> {
        self.writable()?;
        let (when, then) = removal(when, then)?;
        let hit = |x: &Link| x.when == when && (then.is_empty() || x.then == then);
        self.items.retain(|x| !hit(x));
        self.removed.retain(|x| !hit(x));
        self.removed.push(Link { id: 0, when, then, count: 0, ts: util::now(), ..Link::default() });
        self.save()
    }

    /// Back to how it was.
    pub fn restore(&mut self, items: Vec<Link>, removed: Vec<Link>) -> Result<(), Problem> {
        self.writable()?;
        (self.items, self.removed) = (items, removed);
        self.save()
    }
}

// ------------------------------------------------------- learned suggestions
pub(crate) fn esc(s: &str) -> String {
    let (mut out, mut last) = (String::new(), 0);
    for v in vars(s).iter().filter(|v| !v.literal) {
        out.push_str(&format!("{}{{{}}}", &s[last..v.start], &s[v.start..v.end]));
        last = v.end;
    }
    out + &s[last..]
}

/// Render a learned rule using the syntax accepted by teach and import.
pub fn generalize(prev: &str, cmd: &str, pattern: &str) -> (String, String) {
    let (ptoks, ctoks) = (sp::lex(prev), sp::lex(cmd));
    // Show and export the same positions the predictor actually learned.
    if let Some(shape) = crate::templates::shape(prev, &ptoks) {
        if let Some(then) = sp::instantiate(&esc(pattern), &shape.when) {
            let then = if sp::head(cmd) == "git commit" {
                sp::message_tokens(&then).first().map_or_else(|| then.clone(), |t| format!("{}\"{{message}}\"", &then[..t.start]))
            } else { then };
            return (shape.when, then);
        }
    }
    let mut names: Vec<(&str, String)> = vec![];
    let when = if ptoks.iter().any(|t| t.op) {
        esc(prev)
    } else {
        let n_head = sp::head(prev).split_whitespace().count();
        let reused = |v: &str| pattern.contains(sp::SLOT) && ctoks.iter().skip(1).any(|t| !t.op && t.value == v && util::len(v) > 1 && !v.starts_with('-'));
        let (mut parts, mut seen): (Vec<String>, usize) = (vec![], 0);
        for t in &ptoks {
            if t.value.starts_with('-') || seen < n_head {
                parts.push(esc(t.raw(prev)));
                seen += !t.value.starts_with('-') as usize;
            } else if reused(&t.value) {
                if !names.iter().any(|n| n.0 == t.value) {
                    names.push((&t.value, format!("{{{}}}", (b'a' + names.len().min(25) as u8) as char)));
                }
                parts.push(names.iter().find(|n| n.0 == t.value).unwrap().1.clone());
            } else if t.start == ptoks[ptoks.len() - 1].start && t.quote.is_none() && sp::base(&t.value) != t.value && reused(sp::base(&t.value)) {
                // "…/app.git", then "cd app"
                let (name, at) = (sp::base(&t.value), t.value.rfind(sp::base(&t.value)).unwrap_or(0));
                let var = format!("{{{}}}", (b'a' + names.len().min(25) as u8) as char);
                parts.push(format!("{}{var}{}", esc(&t.value[..at]), esc(&t.value[at + name.len()..])));
                names.push((name, var));
            } else if parts.last().map(String::as_str) != Some(ANY) {
                parts.push(ANY.into());
            }
        }
        parts.join(" ")
    };
    let msgs = sp::message_tokens(cmd);
    let (mut out, mut last) = (String::new(), 0);
    for t in ctoks.iter().skip(1).filter(|t| !t.op) {
        let rep = if msgs.iter().any(|m| m.start == t.start) {
            let q = t.quote.unwrap_or('"');
            format!("{q}{{message}}{q}")
        } else if let Some(n) = names.iter().find(|n| n.0 == t.value) {
            n.1.clone()
        } else {
            continue;
        };
        out.push_str(&esc(&cmd[last..t.start]));
        out.push_str(&rep);
        last = t.end;
    }
    (when, out + &esc(&cmd[last..]))
}

/// A command that WHEN matches: 'cp {a} {b}' -> 'cp one two'
pub fn example(when: &str) -> String {
    let mut words = "one two three four five six seven eight nine ten".split(' ');
    let mut names: HashMap<&str, &str> = HashMap::new();
    let (mut out, mut last) = (String::new(), 0);
    for v in vars(when) {
        out.push_str(&when[last..v.start]);
        if v.literal {
            out.push_str(&format!("{{{}}}", v.name));
        } else {
            out.push_str(names.entry(v.name).or_insert_with(|| words.next().unwrap_or("more")));
        }
        last = v.end;
    }
    out.push_str(&when[last..]);
    out.split(' ').map(|w| if w == ANY { "x" } else { w }).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn try_it(when: &str, then: &str, prev: &str) -> Option<String> {
        suggest(when, then, prev, &mut || Some("update readme".into()))
    }

    #[test]
    fn templates() {
        for (when, then, prev, want) in [
            ("mkdir {a}", "cd {a}", "mkdir photos", "cd photos"),
            ("mkdir {a}", "cd {a}", "mkdir -p photos", "cd photos"),
            ("mkdir {a}", "cd {a}", "mkdir 'my dir'", "cd 'my dir'"),
            ("mkdir {a}", "cd {a}", "mkdir a b", ""),
            ("mkdir {a}", "cd {a}", "rmdir photos", ""),
            ("mkdir {a}", "cd {a}", "mkdir", ""),
            ("cp {from} {to}", "diff {from} {to}", "cp a.txt b.txt", "diff a.txt b.txt"),
            ("mv {a} {b}", "mv {b} {a}", "mv x y", "mv y x"),
            ("git clone https://{host}/{user}/{repo}.git", "cd {repo}", "git clone https://github.com/me/app.git", "cd app"),
            ("git clone https://{host}/{user}/{repo}", "gh repo view {user}/{repo}", "git clone https://github.com/me/app", "gh repo view me/app"),
            ("git add {files...}", "git diff --cached {files...}", "git add a.py 'b c.py'", "git diff --cached a.py 'b c.py'"),
            ("git add ...", "git commit -m \"{message}\"", "git add .", "git commit -m \"update readme\""),
            ("git add {f}", "git commit -m \"{f}: {ai: short, past tense}\"", "git add a.py", "git commit -m \"a.py: update readme\""),
            ("git add ...", "git status", "git add", "git status"),
            ("git checkout -b {b}", "git push -u origin {b}", "git checkout -b fix/x", "git push -u origin fix/x"),
            ("git checkout -b {b}", "git push -u origin {b}", "git checkout main", ""),
            ("echo {{a}}", "echo {{a}} b", "echo {a}", "echo {a} b"),
            ("echo ${HOME}", "ls ${HOME}", "echo ${HOME}", "ls ${HOME}"),
            ("make {t}", "echo \"done {t}\"", "make 'a$(x)'", "echo \"done a\\$(x)\""), // escaped inside quotes
            ("get x/{n}", "rm {n}", "get 'x/a;reboot'", "rm 'a;reboot'"),               // and quoted outside them
            ("test {a} {a}", "ok {a}", "test x x", "ok x"),
            ("test {a} {a}", "ok {a}", "test x y", ""),
            ("make {t} && ls", "cat {t}", "make a && ls", "cat a"),
            ("vim {name}.py", "python3 {name}.py", "vim src/main.py", "python3 src/main.py"),
            ("tar -xzf {n}.tar.gz", "cd {n}", "tar -xzf a.b.tar.gz", "cd a.b"),
        ] {
            validate(&json!(when), &json!(then), &json!(50)).unwrap();
            assert_eq!(try_it(when, then, prev).as_deref().unwrap_or(""), want, "{when} | {prev}");
        }
    }

    #[test]
    fn bad_ones_say_why() {
        for (when, then, count, why) in [
            ("", "ls", json!(50), "Both"),
            ("mkdir {a}", "cd {b}", json!(50), "{b}"),
            ("{x}", "ls", json!(50), "program name"),
            ("ls", "cat ...", json!(50), "first command"),
            ("ls", "pwd", json!(1001), "1 to 1000"),
            ("ls", "pwd", json!(0), "1 to 1000"),
            ("ls", "pwd", json!(true), "1 to 1000"),
            ("ls", "mysql -phunter2", json!(50), "password"),
            ("ls\npwd", "ls", json!(50), "single line"),
            ("ls x{a...}", "cat {a}", json!(5), "separate"),
            ("ls", "echo \"{ai: a joke}\"", json!(5), "commit messages"),
            ("ls", "git commit -m \"x\" {ai: a file}", json!(5), "commit messages"),
            ("ls {ai: x}", "pwd", json!(5), "second command"),
            ("ls", "git commit -m \"{message} {ai: more}\"", json!(5), "one part"),
        ] {
            let e = validate(&json!(when), &json!(then), &count).unwrap_err();
            assert!(e.0.contains(why), "{e}");
        }
    }

    #[test]
    fn store_and_hand_edits() {
        let dir = crate::testing::Dir::new();
        let p = dir.path().join("suggestions.json");
        let put = |l: &mut Links, w: &str, t: &str, s: i64, id| l.put(&json!(w), &json!(t), &json!(s), id);
        let mut a = Links::open(&p);
        let x = put(&mut a, "mkdir {a}", "cd {a}", 80, None).unwrap();
        assert!(put(&mut a, "mkdir {a}", "cd {a}", 30, None).unwrap().id == x.id && a.items.len() == 1); // same pair: updated
        let y = put(&mut a, "ls", "pwd", 90, None).unwrap();
        put(&mut a, "ls", "pwd -P", 10, Some(y.id)).unwrap();
        assert!(put(&mut a, "mkdir {a}", "cd {a}", 1, Some(y.id)).is_err());
        let mut b = Links::open(&p);
        assert_eq!(b.items, a.items);
        std::fs::write(&p, "[{oops").unwrap();
        b.refresh();
        assert!(b.error.is_some() && b.items.len() == 2); // keeps working with the last good set
        assert!(put(&mut b, "a", "b", 1, None).unwrap_err().0.contains("Fix the file"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "[{oops"); // and never overwrites the broken file
        std::fs::write(&p, r#"[{"when": "a", "then": "b"}, {"when": "c", "then": "d"}]"#).unwrap();
        b.refresh();
        // As 0.2 wrote them: with a score, and 0 for never.
        std::fs::write(&p, r#"[{"when": "a", "then": "b", "score": 40}, {"when": "a", "then": "c", "score": 0, "ts": 5}]"#).unwrap();
        b.refresh();
        assert!(b.items.len() == 1 && b.items[0].count == 40 && b.removed.len() == 1 && b.removed[0].ts == 5.0);
        std::fs::write(&p, r#"[{"when": "a", "then": "b"}, {"when": "c", "then": "d"}]"#).unwrap();
        b.refresh();
        assert!(b.error.is_none() && b.items[1].id == 2 && b.items[0].count == DEFAULT_COUNT);
    }

    #[test]
    fn preferences_are_exclusive_and_reversible() {
        let d = crate::testing::Dir::new();
        let path = d.home().links();
        let mut links = Links::open(&path);
        let taught = links.teach("git add ...", "git diff", None).unwrap();
        links.prefer("git add ...", Some("git diff")).unwrap();
        assert!(Links::open(&path).items[0].preferred);
        links.prefer("git add ...", Some("git status")).unwrap();
        assert_eq!(links.items.iter().filter(|x| x.preferred).count(), 1);
        links.prefer("git add ...", None).unwrap();
        assert_eq!(links.items.len(), 1);
        assert_eq!(links.items[0].id, taught.id);
        assert_eq!(links.items[0].origin, Origin::Taught);
        assert!(!links.items[0].preferred);
    }

    #[test]
    fn learned_ones_use_the_same_syntax() {
        for (prev, cmd, when, then) in [
            ("mkdir api", "cd api", "mkdir {dir}", "cd {dir}"),
            ("git checkout -b x1", "git push -u origin x1", "git checkout -b {branch}", "git push -u origin {branch}"),
            ("cp aa bb", "diff bb aa", "cp {from} {to}", "diff {to} {from}"),
            ("git add README.md", "git commit -m \"docs\"", "git add {file}", "git commit -m \"{message}\""),
            ("git clone https://x.io/me/app.git", "cd app", "git clone https://x.io/me/{a}.git", "cd {a}"),
            ("cd src && ls", "pwd", "cd src && ls", "pwd"),
            ("awk '{print}' f1", "cat f1", "awk ... {a}", "cat {a}"),
            ("echo '{x}' && ls", "pwd", "echo '{{x}}' && ls", "pwd"),
        ] {
            assert_eq!(generalize(prev, cmd, &sp::abstracted(cmd, prev)), (when.into(), then.into()));
            validate(&json!(when), &json!(then), &json!(50)).unwrap();
            let want = if then.contains("{message}") { "git commit -m \"update readme\"" } else { cmd };
            assert_eq!(try_it(when, then, prev).unwrap(), want);
        }
    }
}
