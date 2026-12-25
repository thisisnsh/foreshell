//! Connections: "after WHEN, suggest THEN", with template variables and a score.
//!
//!     mkdir {dir}                                ->  cd {dir}
//!     git clone https://{host}/{user}/{repo}.git ->  cd {repo}
//!     git add ...                                ->  git commit -m "{message}"
//!
//!     {name}      one argument, or part of one (v{major}.{minor})
//!     {name...}   one or more arguments
//!     ...         anything or nothing, not captured (its own word, WHEN only)
//!     {message}   in THEN: a commit message written from the staged files
//!     {{x}}       a literal {x}
//!
//! The score (0-100) competes with foreshell's own confidence, in percent: the highest is
//! offered. 0 means never. People's own connections are in ~/.foreshell/connections.json,
//! which is safe to edit by hand.
use crate::shellparse::{self as sp, Tok};
use crate::store::{is_sensitive, is_usable};
use crate::util;
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const DEFAULT_SCORE: i64 = 90;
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

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: i64,
    pub when: String,
    pub then: String,
    pub score: i64,
}

impl Link {
    pub fn json(&self) -> Value {
        json!({"id": self.id, "when": self.when, "then": self.then, "score": self.score})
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
}

pub fn vars(s: &str) -> Vec<Var<'_>> {
    fn one(s: &str, i: usize) -> Option<Var<'_>> {
        if let Some(rest) = s[i..].strip_prefix("{{") {
            if let Some(n) = rest.find("}}").filter(|&n| !rest[..n].contains('\n')) {
                return Some(Var { start: i, end: i + n + 4, name: &rest[..n], many: false, literal: true });
            }
        }
        let rest = &s[i + 1..];
        let n = rest.find('}').filter(|_| !s[..i].ends_with('$'))?;
        let (name, many) = rest[..n].strip_suffix(ANY).map_or((&rest[..n], false), |x| (x, true));
        let ok = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        ok.then_some(Var { start: i, end: i + n + 2, name, many, literal: false })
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
    vars(tmpl).into_iter().filter(|v| !v.literal).map(|v| v.name).collect()
}

/// The variable that is all of `s`, if there is one.
fn whole(s: &str) -> Option<(&str, bool)> {
    vars(s).into_iter().find(|v| !v.literal && v.start == 0 && v.end == s.len()).map(|v| (v.name, v.many))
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
pub fn validate(when: &Value, then: &Value, score: &Value) -> Result<(String, String, i64), Problem> {
    let text = |v: &Value| v.as_str().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).ok_or(Problem::from("Both commands are needed."));
    let (when, then) = (text(when)?, text(then)?);
    if when.contains('\n') || then.contains('\n') || util::len(&when).max(util::len(&then)) > 400 {
        return Err("Each command must be a single line under 400 characters.".into());
    }
    if is_sensitive(&when) || is_sensitive(&then) {
        return Err("That looks like it contains a password or token, so it wasn't saved.".into());
    }
    let score = score.as_f64().filter(|s| (0.0..=100.0).contains(s)).ok_or(Problem::from("The score must be a number from 0 to 100."))?;
    let first = sp::lex(&when);
    if first.first().map_or(true, |t| t.value == ANY || whole(&t.value).is_some()) {
        return Err("The first command must start with a program name, like mkdir.".into());
    }
    if let Some(v) = vars(&when).iter().find(|v| v.many && !first.iter().any(|t| t.value == when[v.start..v.end])) {
        return Err(format!("{} must be a separate word.", &when[v.start..v.end]).into());
    }
    let known = variables(&when);
    if let Some(v) = variables(&then).iter().find(|v| !known.contains(v) && **v != "message") {
        return Err(format!("{{{v}}} is used in the second command but not in the first.").into());
    }
    if sp::lex(&then).iter().any(|t| t.value == ANY) {
        return Err("... only works in the first command. Name it, like {files...}, to reuse it.".into());
    }
    Ok((when, then, score.round_ties_even() as i64))
}

/// Someone's own connections. The file is read again when it changes on disk.
pub struct Links {
    path: PathBuf,
    pub items: Vec<Link>,
    pub error: Option<String>,
    sig: Option<(i64, i64, u64, u64)>,
}

impl Links {
    pub fn open(path: &Path) -> Links {
        let mut l = Links { path: path.into(), items: vec![], error: None, sig: None };
        l.refresh();
        l
    }

    fn stat(&self) -> Option<(i64, i64, u64, u64)> {
        self.path.metadata().ok().map(|m| (m.mtime(), m.mtime_nsec(), m.size(), m.ino()))
    }

    pub fn refresh(&mut self) {
        let sig = self.stat();
        if sig == self.sig && sig.is_some() {
            return;
        }
        self.sig = sig;
        if sig.is_none() {
            (self.items, self.error) = (vec![], None);
            return;
        }
        match self.read() {
            Ok(items) => (self.items, self.error) = (items, None),
            // keep the last good set
            Err(e) => self.error = Some(format!("{}: {e}", self.path.file_name().unwrap_or_default().to_string_lossy())),
        }
    }

    fn read(&self) -> Result<Vec<Link>, String> {
        let raw = std::fs::read(&self.path).map_err(|e| e.to_string())?;
        let rows: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        let mut items = Vec::new();
        for (n, r) in rows.as_array().ok_or("it should be a list of connections")?.iter().enumerate() {
            let score = r.get("score").cloned().unwrap_or(json!(DEFAULT_SCORE));
            let (when, then, score) = validate(&r["when"], &r["then"], &score).map_err(|e| e.0)?;
            items.push(Link { id: r["id"].as_i64().unwrap_or(n as i64 + 1), when, then, score });
        }
        if items.iter().map(|x| x.id).collect::<HashSet<_>>().len() != items.len() {
            for (n, x) in items.iter_mut().enumerate() {
                x.id = n as i64 + 1;
            }
        }
        Ok(items)
    }

    fn save(&mut self) -> Result<(), Problem> {
        let rows: Vec<_> = self.items.iter().map(Link::json).collect();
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
        self.items.iter().position(|x| x.id == id).ok_or_else(|| format!("There is no connection {id}.").into())
    }

    /// Add a connection, or change the one with this id. The same pair is never stored twice.
    pub fn put(&mut self, when: &Value, then: &Value, score: &Value, id: Option<i64>) -> Result<Link, Problem> {
        self.writable()?;
        let (when, then, score) = validate(when, then, score)?;
        let same = self.items.iter().position(|x| x.when == when && x.then == then);
        let i = match (id, same) {
            (Some(id), same) => {
                let i = self.index(id)?;
                if same.is_some_and(|s| s != i) {
                    return Err("You already have that connection.".into());
                }
                i
            }
            (None, Some(i)) => i,
            (None, None) => {
                let id = self.items.iter().map(|x| x.id).max().unwrap_or(0) + 1;
                self.items.push(Link { id, when: String::new(), then: String::new(), score });
                self.items.len() - 1
            }
        };
        self.items[i] = Link { id: self.items[i].id, when, then, score };
        self.save()?;
        Ok(self.items[i].clone())
    }

    /// Add many at once. One that's there already gets the new score.
    pub fn merge(&mut self, rows: &[(String, String, i64)]) -> Result<(), Problem> {
        self.writable()?;
        for (when, then, score) in rows {
            match self.items.iter_mut().find(|x| x.when == *when && x.then == *then) {
                Some(x) => x.score = *score,
                None => {
                    let id = self.items.iter().map(|x| x.id).max().unwrap_or(0) + 1;
                    self.items.push(Link { id, when: when.clone(), then: then.clone(), score: *score });
                }
            }
        }
        self.save()
    }

    pub fn remove(&mut self, id: i64) -> Result<Link, Problem> {
        self.writable()?;
        let i = self.index(id)?;
        let x = self.items.remove(i);
        self.save()?;
        Ok(x)
    }
}

// ------------------------------------------------------- learned connections
fn esc(s: &str) -> String {
    let (mut out, mut last) = (String::new(), 0);
    for v in vars(s).iter().filter(|v| !v.literal) {
        out.push_str(&format!("{}{{{}}}", &s[last..v.start], &s[v.start..v.end]));
        last = v.end;
    }
    out + &s[last..]
}

/// ("git checkout -b x", "git push origin x") -> ("git checkout -b {a}", "git push origin {a}")
pub fn generalize(prev: &str, cmd: &str) -> (String, String) {
    let (ptoks, ctoks) = (sp::lex(prev), sp::lex(cmd));
    let mut names: Vec<(&str, String)> = vec![];
    let when = if ptoks.iter().any(|t| t.op) {
        esc(prev)
    } else {
        let n_head = sp::head(prev).split_whitespace().count();
        let reused = |v: &str| ctoks.iter().skip(1).any(|t| !t.op && t.value == v && util::len(v) > 1 && !v.starts_with('-'));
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

/// A connection foreshell picked up itself.
#[derive(Clone, Debug)]
pub struct Learned {
    pub when: String,
    pub then: String,
    pub count: u32,
    pub score: i64, // how often THEN follows that kind of command, in percent
    pub example: String,
}

/// Is one a single slip of the finger away from the other?
fn slip(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[same..], &b[same..]);
    a != b && a.len().min(b.len()) > 3
        && (x.get(1..) == y.get(1..) && !x.is_empty() || x.get(1..) == Some(y) || Some(x) == y.get(1..)
            || (x.len() > 1 && y.len() > 1 && x[0] == y[1] && x[1] == y[0] && x[2..] == y[2..]))
}

pub fn learned(transitions: &[(String, String, u32)], min_count: u32) -> Vec<Learned> {
    let mut pairs: IndexMap<(String, String), (u32, String, String)> = IndexMap::new();
    let mut totals: HashMap<String, u32> = HashMap::new();
    for (prev, cmd, k) in transitions {
        let hd = sp::head(prev);
        if hd.is_empty() || sp::lex(cmd).is_empty() {
            continue;
        }
        let p = pairs.entry(generalize(prev, cmd)).or_default();
        *p = (p.0 + k, hd.clone(), prev.clone());
        *totals.entry(hd).or_default() += k;
    }
    // "git sttaus", then "git status": worth suggesting, but not a habit to show.
    let typo = |p: &str, cmd: &str| {
        let (hd, seen) = (sp::head(cmd), |h: &str| totals.get(h).copied().unwrap_or(0));
        slip(p, &hd) && seen(p) <= 5 && seen(&hd) >= 10 * seen(p)
    };
    let mut out: Vec<Learned> = pairs
        .into_iter()
        .filter(|((_, then), p)| !typo(&p.1, then))
        .filter(|(_, p)| p.0 >= min_count)
        .map(|((when, then), (count, hd, example))| {
            let score = (100.0 * count as f64 / totals[&hd] as f64).round_ties_even() as i64;
            Learned { when, then, count, score, example }
        })
        .collect();
    out.sort_by(|a, b| (b.count as i64 * b.score).cmp(&(a.count as i64 * a.score)).then_with(|| (&a.when, &a.then).cmp(&(&b.when, &b.then))));
    out
}

pub fn usable(cmd: Option<String>) -> Option<String> {
    cmd.filter(|c| is_usable(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typos_are_not_habits() {
        for (a, b) in [("git sttaus", "git status"), ("git statys", "git status"), ("git statu", "git status"), ("bfdl", "bdfl"), ("git status", "git statuss")] {
            assert!(slip(a, b), "{a} {b}");
        }
        for (a, b) in [("cd", "cp"), ("git push", "git pull"), ("git status", "git status"), ("status", "git status"), ("mkdir", "rmdir")] {
            assert!(!slip(a, b), "{a} {b}");
        }
        let t = |a: &str, b: &str, n| (a.to_string(), b.to_string(), n);
        let l = learned(&[t("git sttaus", "git status", 2), t("git status", "git diff", 40)], 2);
        assert_eq!(l.iter().map(|l| l.when.as_str()).collect::<Vec<_>>(), ["git status"]);
    }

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
            ("tar -xzf {n}.tar.gz", "cd {n}", "tar -xzf a.b.tar.gz", "cd a.b"),
        ] {
            validate(&json!(when), &json!(then), &json!(50)).unwrap();
            assert_eq!(try_it(when, then, prev).as_deref().unwrap_or(""), want, "{when} | {prev}");
        }
    }

    #[test]
    fn bad_connections_say_why() {
        for (when, then, score, why) in [
            ("", "ls", json!(50), "Both"),
            ("mkdir {a}", "cd {b}", json!(50), "{b}"),
            ("{x}", "ls", json!(50), "program name"),
            ("ls", "cat ...", json!(50), "first command"),
            ("ls", "pwd", json!(101), "0 to 100"),
            ("ls", "pwd", json!("9"), "0 to 100"),
            ("ls", "pwd", json!(true), "0 to 100"),
            ("ls", "mysql -phunter2", json!(50), "password"),
            ("ls\npwd", "ls", json!(50), "single line"),
            ("ls x{a...}", "cat {a}", json!(5), "separate"),
        ] {
            let e = validate(&json!(when), &json!(then), &score).unwrap_err();
            assert!(e.0.contains(why), "{e}");
        }
    }

    #[test]
    fn store_and_hand_edits() {
        let dir = crate::testing::Dir::new();
        let p = dir.path().join("connections.json");
        let put = |l: &mut Links, w: &str, t: &str, s: i64, id| l.put(&json!(w), &json!(t), &json!(s), id);
        let mut a = Links::open(&p);
        let x = put(&mut a, "mkdir {a}", "cd {a}", 80, None).unwrap();
        assert!(put(&mut a, "mkdir {a}", "cd {a}", 30, None).unwrap().id == x.id && a.items.len() == 1); // same pair: updated
        let y = put(&mut a, "ls", "pwd", 90, None).unwrap();
        put(&mut a, "ls", "pwd -P", 10, Some(y.id)).unwrap();
        assert!(put(&mut a, "mkdir {a}", "cd {a}", 1, Some(y.id)).is_err() && a.remove(99).is_err());
        let mut b = Links::open(&p);
        assert_eq!(b.items, a.items);
        std::fs::write(&p, "[{oops").unwrap();
        b.refresh();
        assert!(b.error.is_some() && b.items.len() == 2); // keeps working with the last good set
        assert!(put(&mut b, "a", "b", 1, None).unwrap_err().0.contains("Fix the file"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "[{oops"); // and never overwrites the broken file
        std::fs::write(&p, r#"[{"when": "a", "then": "b"}, {"when": "c", "then": "d"}]"#).unwrap();
        b.refresh();
        assert!(b.error.is_none() && b.items[1].id == 2 && b.items[0].score == DEFAULT_SCORE);
    }

    #[test]
    fn learned_connections_use_the_same_syntax() {
        for (prev, cmd, when, then) in [
            ("mkdir api", "cd api", "mkdir {a}", "cd {a}"),
            ("git checkout -b x1", "git push -u origin x1", "git checkout -b {a}", "git push -u origin {a}"),
            ("cp aa bb", "diff bb aa", "cp {a} {b}", "diff {b} {a}"),
            ("git add README.md", "git commit -m \"docs\"", "git add ...", "git commit -m \"{message}\""),
            ("cd src && ls", "pwd", "cd src && ls", "pwd"),
            ("awk '{print}' f1", "cat f1", "awk ... {a}", "cat {a}"),
            ("echo '{x}' && ls", "pwd", "echo '{{x}}' && ls", "pwd"),
        ] {
            assert_eq!(generalize(prev, cmd), (when.into(), then.into()));
            validate(&json!(when), &json!(then), &json!(50)).unwrap();
            let want = if then.contains("{message}") { "git commit -m \"update readme\"" } else { cmd };
            assert_eq!(try_it(when, then, prev).unwrap(), want);
        }
        let t = |a: &str, b: &str, k| (a.to_owned(), b.to_owned(), k);
        let rows = learned(&[t("mkdir a1", "cd a1", 2), t("mkdir b1", "cd b1", 1), t("mkdir c1", "ls", 1)], 1);
        let got: Vec<_> = rows.iter().map(|r| (r.when.as_str(), r.then.as_str(), r.count, r.score)).collect();
        assert_eq!(got, [("mkdir {a}", "cd {a}", 3, 75), ("mkdir ...", "ls", 1, 25)]);
    }
}
